mod actions;
pub(crate) mod approvals;
mod binding;
mod composer;
mod creation;
mod denials;
mod editing;
mod events;
pub(crate) mod gateway;
mod generation;
mod goals;
pub(crate) mod history;
mod intent;
mod interactions;
pub(crate) mod lease;
mod message_recovery;
mod metadata;
pub(crate) mod permissions;
mod recovery;
mod reference_context;
mod review;
mod route;
mod shell_changes;
mod status;
mod supervisor;
mod telemetry;
mod usage;
mod workspace_read;

use crate::{
    ClientError, Result,
    application::connections::ConnectionPool,
    remote::{Remote, bridge::Bridge, recovery::Recovery},
    servers::start,
    store::LocalStore,
};
use generation::{Generation, Recipe};
use remote_codex_core::session::{EnvironmentState, SessionBinding, SessionEvent};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tokio::sync::{broadcast, watch};

/// Stable session owner. Replacing a generation never releases this lease or frontend.
pub(crate) struct LocalRuntime {
    generation: RwLock<Arc<Generation>>,
    pub(crate) binding: SessionBinding,
    pub(crate) remote: Arc<Remote>,
    store: LocalStore,
    lease: lease::Lease,
    workspace_lock: crate::workspace_lock::WorkspaceLock,
    has_history: AtomicBool,
    temporary: bool,
    history_revision: watch::Sender<history::HistoryRevision>,
    history_gate: tokio::sync::Mutex<()>,
    summary: Arc<metadata::SummaryWork>,
    recipe: Recipe,
    pub(crate) recovery: Arc<Recovery>,
    intent: Mutex<intent::Intent>,
    turn_gate: tokio::sync::Mutex<()>,
    goal_gate: tokio::sync::Mutex<()>,
    events: broadcast::Sender<SessionEvent>,
    native_events: broadcast::Sender<Value>,
    closed: watch::Sender<Option<Option<String>>>,
    event_task: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    shutdown_once: tokio::sync::OnceCell<()>,
}

pub(crate) struct OpenOptions<'a> {
    pub(crate) directory: &'a Path,
    pub(crate) connections: &'a ConnectionPool,
    pub(crate) expected_build: &'a str,
    pub(crate) program: &'a remote_codex_adapter::program::Launch,
    pub(crate) home: PathBuf,
    pub(crate) existing: Option<SessionBinding>,
    pub(crate) takeover: bool,
    pub(crate) mcp: crate::extensions::mcp::RemoteMcp,
    pub(crate) mcp_plan: crate::extensions::mcp::McpPlan,
    pub(crate) extension_rules: crate::extensions::routing::ExtensionRules,
    pub(crate) mcp_source: Option<String>,
    pub(crate) progress: Option<Arc<dyn Fn(crate::progress::PrepareEvent) + Send + Sync>>,
}

impl LocalRuntime {
    pub(crate) async fn open(
        store: &LocalStore,
        remote: Arc<Remote>,
        options: OpenOptions<'_>,
    ) -> Result<Arc<Self>> {
        let home = options.home;
        if let Some(binding) = &options.existing {
            binding::validate(binding, &remote, &home)?;
        }
        let progress = options.progress.unwrap_or_else(|| Arc::new(|_| {}));
        progress(crate::progress::PrepareEvent::Stage(
            crate::progress::PrepareStage::Synchronize,
        ));
        let snapshot = remote.synchronize(store).await?;
        let mode = match &options.existing {
            Some(binding) => binding.execution_mode.clone(),
            None => execution_mode(&snapshot.effective)?.to_owned(),
        };
        let remote = if mode == "sandboxed"
            && execution_mode(&snapshot.effective)? == "unrestricted"
            && !Bridge::supports_sandbox(&remote)
            && remote.deferred_upgrade()
        {
            match remote
                .retry_deferred_upgrade(store, Some(options.expected_build))
                .await
            {
                Ok(Some(upgraded)) => {
                    let upgraded = Arc::new(upgraded);
                    options
                        .connections
                        .replace_if_same(&remote, upgraded.clone())
                        .await;
                    upgraded
                }
                Ok(None) => remote,
                Err(start::Error::Other(error)) if error.code() == "SERVICE_UPDATE_BUSY" => remote,
                Err(error) => return Err(error.into()),
            }
        } else {
            remote
        };
        let lease = match &options.existing {
            Some(binding) => Some(
                lease::Lease::acquire(options.directory, &binding.session.id, options.takeover)
                    .await?,
            ),
            None => None,
        };
        let cwd = options.mcp.project.path.clone();
        let workspace_lock = crate::workspace_lock::WorkspaceLock::acquire(
            options.directory,
            &remote.server.id,
            Some(&cwd),
            false,
        )?;
        let recipe = Recipe {
            store: store.clone(),
            program: options.program.clone(),
            runtime_cache: options.directory.join("cache/runtime"),
            home,
            cwd,
            mode,
            revision: snapshot.revision.saved,
            mcp: options.mcp,
            extension_rules: options.extension_rules,
            mcp_source: options.mcp_source,
            config: snapshot.effective,
            restore_workspace_read: false,
        };
        let recovery = Arc::new(Recovery::new(store.clone(), remote.server.id.clone()));
        let generation = recipe
            .open(
                remote.clone(),
                options
                    .existing
                    .as_ref()
                    .map_or(remote_codex_adapter::thread::OpenSource::New, |b| {
                        remote_codex_adapter::thread::OpenSource::Resume(&b.session.id)
                    }),
                options.mcp_plan,
                recovery.clone(),
                &*progress,
                None,
            )
            .await?;
        Self::from_generation(
            store,
            remote,
            recipe,
            generation,
            recovery,
            (lease, workspace_lock),
            options.existing.is_some(),
        )
        .await
    }

    async fn from_generation(
        store: &LocalStore,
        remote: Arc<Remote>,
        recipe: Recipe,
        generation: Generation,
        recovery: Arc<Recovery>,
        locks: (Option<lease::Lease>, crate::workspace_lock::WorkspaceLock),
        persisted: bool,
    ) -> Result<Arc<Self>> {
        let (lease, workspace_lock) = locks;
        let binding = generation.native.binding().clone();
        let prepared = async {
            let lease = match lease {
                Some(lease) => lease,
                None => lease::Lease::acquire(&store.directory, &binding.session.id, false).await?,
            };
            if persisted {
                store.save_session(&binding).await?;
            }
            store
                .remember_workspace(&remote.server.id, &recipe.cwd)
                .await?;
            Ok::<_, ClientError>(lease)
        }
        .await;
        let lease = match prepared {
            Ok(lease) => lease,
            Err(error) => {
                generation.close().await;
                return Err(error);
            }
        };
        let status = generation.native.initial_status();
        let temporary = generation.native.bootstrap()["thread"]["ephemeral"] == true;
        let runtime = Arc::new(Self {
            generation: RwLock::new(Arc::new(generation)),
            binding,
            remote,
            store: store.clone(),
            lease,
            recipe,
            workspace_lock,
            recovery,
            has_history: AtomicBool::new(persisted),
            temporary,
            history_revision: watch::channel(history::HistoryRevision::default()).0,
            history_gate: tokio::sync::Mutex::new(()),
            summary: Arc::default(),
            intent: Mutex::new(intent::Intent::with_status(status)),
            turn_gate: tokio::sync::Mutex::new(()),
            goal_gate: tokio::sync::Mutex::new(()),
            events: broadcast::channel(256).0,
            native_events: broadcast::channel(256).0,
            closed: watch::channel(None).0,
            event_task: Mutex::new(Vec::new()),
            shutdown_once: tokio::sync::OnceCell::new(),
        });
        if !temporary && let Err(error) = runtime.load_goal().await {
            runtime.shutdown().await;
            return Err(error);
        }
        events::start(&runtime)?;
        Ok(runtime)
    }

    fn current(&self) -> Result<Arc<Generation>> {
        self.generation
            .read()
            .map(|g| g.clone())
            .map_err(|_| ClientError::RemoteResponse)
    }

    pub(crate) async fn shutdown(&self) {
        self.shutdown_once
            .get_or_init(|| self.finish_shutdown())
            .await;
    }

    pub(crate) fn persisted_session_id(&self) -> Option<&str> {
        self.has_history
            .load(Ordering::Acquire)
            .then_some(self.binding.session.id.as_str())
    }

    async fn finish_shutdown(&self) {
        self.closed.send_if_modified(|state| {
            if state.is_none() {
                *state = Some(None);
                true
            } else {
                false
            }
        });
        self.recovery.publish(EnvironmentState::Closed);
        let _summary = self.summary.barrier.lock().await;
        if let Ok(generation) = self.current() {
            generation.detach().await;
            let _ = self
                .refresh_summary(
                    &generation,
                    || !*self.lease.revoked.borrow(),
                    metadata::SummaryWrite::Display,
                )
                .await;
            generation.close().await;
        }
        self.lease.release();
        self.workspace_lock.release();
    }
}

pub(crate) fn execution_mode(config: &crate::config::EffectiveConfig) -> Result<&str> {
    match config.get(&crate::config::ConfigKey::ExecutionMode) {
        Some(crate::config::ConfigValue::Text(mode)) => Ok(mode),
        _ => Err(ClientError::RemoteResponse),
    }
}

pub(crate) fn environment_id(server: &str) -> String {
    format!("rc_{}", server.replace('-', ""))
}

pub(crate) fn codex_home() -> Result<PathBuf> {
    let path = match std::env::var_os("CODEX_HOME") {
        Some(value) => PathBuf::from(value),
        None => remote_codex_platform::fs::home_dir()?.join(".codex"),
    };
    if !path.is_absolute() {
        return Err(ClientError::Argument(
            "CODEX_HOME must be an absolute local directory",
        ));
    }
    std::fs::create_dir_all(&path)?;
    Ok(path.canonicalize()?)
}

impl Drop for LocalRuntime {
    fn drop(&mut self) {
        if let Ok(generation) = self.generation.get_mut() {
            generation.bridge.close();
            generation.native.stop();
        }
        if let Ok(mut tasks) = self.event_task.lock() {
            for task in tasks.drain(..) {
                task.abort();
            }
        }
    }
}
