use super::*;
use crate::{
    extensions::{
        mcp::{McpPlan, RemoteMcp},
        routing::ExtensionRules,
        skills::{SkillMap, SkillSelection},
    },
    progress::{PrepareEvent, PrepareStage},
    remote::bridge::{Bridge, BridgeSessionContext},
    store::LocalStore,
};
use remote_codex_adapter::thread::{Codex, OpenSource, OpenThread, Thread};

static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub(super) struct Recipe {
    pub store: LocalStore,
    pub program: remote_codex_adapter::program::Launch,
    pub runtime_cache: PathBuf,
    pub home: PathBuf,
    pub cwd: String,
    pub mode: String,
    pub revision: i64,
    pub mcp: RemoteMcp,
    pub extension_rules: ExtensionRules,
    pub mcp_source: Option<String>,
    pub config: crate::config::EffectiveConfig,
    pub restore_workspace_read: bool,
}

pub(super) struct Generation {
    pub generation_id: u64,
    pub native: Thread,
    pub bridge: Bridge,
    pub skills: SkillMap,
    pub workspace_read_configured: bool,
    pub approvals: Arc<approvals::Approvals>,
    pub permissions: Arc<permissions::Permissions>,
    pub denials: Mutex<super::denials::DeniedReviews>,
    pub pending_requests: Mutex<interactions::PendingRequests>,
    detached: tokio::sync::OnceCell<()>,
    closed: tokio::sync::OnceCell<()>,
}

impl Recipe {
    pub(super) fn resolve_mcp(&self, environment: &str) -> Result<McpPlan> {
        let plan = self.mcp.resolve(
            &self.home,
            environment,
            self.mcp_source.as_deref(),
            &self.program.disabled_mcp,
            &self.extension_rules,
        )?;
        plan.trust.require_approval()?;
        Ok(plan)
    }

    pub(super) async fn open(
        &self,
        remote: Arc<Remote>,
        source: OpenSource<'_>,
        mcp: McpPlan,
        recovery: Arc<Recovery>,
        progress: &(dyn Fn(PrepareEvent) + Send + Sync),
        expected_skills: Option<&SkillMap>,
    ) -> Result<Generation> {
        let generation_id = NEXT_GENERATION
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| ClientError::RemoteResponse)?;
        let environment = super::environment_id(&remote.server.id);
        let program = remote_codex_adapter::program::inspect(&self.program).await?;
        let workspace_read = workspace_read::requested(source, self.restore_workspace_read)
            && workspace_read::native_supports(&program.version)
            && !mcp.config.contains_key(workspace_read::CONFIG_KEY)
            && !self
                .program
                .disabled_mcp
                .contains(workspace_read::SERVER_NAME);
        let runtime = if let Some(path) = self.config.remote_codex_path() {
            crate::runtime::verify_installed(
                &remote.ssh,
                &remote.server.endpoint,
                path,
                &program.version,
                progress,
            )
            .await?;
            remote_codex_protocol::ExecutionRuntime::Installed { path: path.into() }
        } else {
            crate::runtime::prepare(
                &remote.ssh,
                &remote.server.endpoint,
                &self.runtime_cache,
                &program.version,
                remote.server.runtime.as_ref(),
                self.config.service_data_dir(),
                progress,
            )
            .await?
            .reference()
        };
        program.verify()?;
        progress(PrepareEvent::Stage(PrepareStage::ConnectExecution));
        let approvals = Arc::new(approvals::Approvals::default());
        let permissions = Arc::new(permissions::Permissions::default());
        // An older sandboxed session still needs remote sandbox checks even
        // when the latest server default permits unrestricted execution.
        let require_sandbox =
            self.mode == "sandboxed" && execution_mode(&self.config)? == "unrestricted";
        let bridge = Bridge::start(
            remote.clone(),
            (self.revision, require_sandbox, &self.cwd, workspace_read),
            runtime,
            mcp.commands,
            BridgeSessionContext {
                store: self.store.clone(),
                approvals: approvals.clone(),
                permissions: permissions.clone(),
                recovery,
            },
        )
        .await?;
        progress(PrepareEvent::Stage(PrepareStage::StartLocalCodex));
        let mut launch = self.program.clone();
        launch.path.clone_from(&program.path);
        let codex = match Codex::start(&launch, &self.home).await {
            Ok(codex) => codex,
            Err(error) => {
                bridge.detach().await;
                return Err(error.into());
            }
        };
        let prepared = async {
            program.verify()?;
            codex
                .register_environment(&environment, &bridge.url)
                .await?;
            let skills = SkillMap::prepare(
                &codex, &remote, &self.home, progress, expected_skills,
                SkillSelection {
                    workspace: &self.cwd,
                    rules: &self.extension_rules,
                    sync_by_default: matches!(
                        self.config.get(&crate::config::ConfigKey::SyncSkills),
                        Some(crate::config::ConfigValue::Boolean(true))
                    ),
                },
            ).await?;
            let mut overrides = mcp.config;
            let workspace_read = bridge
                .workspace_read
                .as_ref()
                .and_then(|command| workspace_read::settings(command, &environment, &self.cwd));
            let registered_workspace_read = workspace_read.is_some();
            if let Some(settings) = workspace_read {
                overrides.insert(workspace_read::CONFIG_KEY.into(), settings);
            }
            if let Some(settings) = skills.local_override(&self.home, &self.program.disabled_skills)? {
                overrides.insert("skills.config".into(), settings);
            }
            progress(PrepareEvent::Stage(PrepareStage::OpenLocalSession));
            let opened = codex
                .open(OpenThread {
                    environment: &environment,
                    directory: &self.cwd,
                    execution_mode: &self.mode,
                    source,
                    mcp: overrides,
                    instructions: skills.instructions(),
                })
                .await?;
            let full = opened.full_access;
            let binding = SessionBinding {
                server_id: remote.server.id.clone(),
                remote_identity: remote.identity.identity.clone(),
                environment_id: environment,
                codex_home: self.home.to_string_lossy().into_owned(),
                codex_version: program.version.clone(),
                execution_mode: self.mode.clone(),
                revision: self.revision,
                session: opened.session.clone(),
            };
            if matches!(source, OpenSource::Resume(id) if id != binding.session.id) {
                return Err(ClientError::RemoteResponse);
            }
            let restoring = match source {
                OpenSource::Resume(_) => true,
                OpenSource::Frontend(creation) => creation.allow_full_access,
                OpenSource::New => false,
            };
            let id = binding.session.id.clone();
            let native = codex.bind(opened, binding, restoring).map_err(|error| {
                if matches!(source, OpenSource::Frontend(_)) {
                    remote_codex_protocol::Fault::unknown(&format!("Codex created thread {id}, but its execution settings could not be validated: {error}. Do not repeat creation automatically."))
                } else { error }
            })?;
            if matches!(source, OpenSource::Resume(_)) && expected_skills.is_some() {
                native.pause_goal_for_recovery().await?;
            }
            permissions.restore(&bridge.channel, &native.binding().session.id, full)?;
            permissions.attach(codex.clone())?;
            Ok::<_, ClientError>((native, skills, registered_workspace_read))
        }
        .await;
        match prepared {
            Ok((native, skills, workspace_read_configured)) => Ok(Generation {
                generation_id,
                native,
                bridge,
                skills,
                workspace_read_configured,
                approvals,
                permissions,
                denials: Mutex::default(),
                pending_requests: Mutex::default(),
                detached: tokio::sync::OnceCell::new(),
                closed: tokio::sync::OnceCell::new(),
            }),
            Err(error) => {
                bridge.detach().await;
                codex.shutdown().await;
                Err(error)
            }
        }
    }
}

impl Generation {
    pub(super) async fn detach(&self) {
        self.detached.get_or_init(|| self.bridge.detach()).await;
    }

    pub(super) async fn close(&self) {
        self.closed
            .get_or_init(|| async {
                self.approvals.clear();
                self.permissions.clear();
                if let Ok(mut denials) = self.denials.lock() {
                    denials.clear();
                }
                self.detach().await;
                self.native.shutdown().await;
            })
            .await;
    }
}

impl Drop for Generation {
    fn drop(&mut self) {
        self.bridge.close();
        self.native.stop();
    }
}
