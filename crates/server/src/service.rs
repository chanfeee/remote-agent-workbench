mod jobs;

use crate::{
    Checked, Result,
    config::{canonical_directory, workspace_identity},
    execution::{Execution, Input},
    storage::Store,
};
use remote_codex_protocol::{Call, Fault, FileRequest, Hello, Request, VERSION};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{Mutex, Notify, Semaphore};

const MAX_WORKSPACE_TEXT_STREAMS: usize = 4;

pub struct Service {
    pub store: Store,
    pub(crate) root: PathBuf,
    executions: Mutex<HashMap<String, Arc<Execution>>>,
    shutting_down: AtomicBool,
    shutdown_signal: Notify,
    build_id: String,
    profiles: crate::profiles::Profiles,
    files: std::sync::Mutex<crate::files::Files>,
    pub(crate) workspace_text_streams: Arc<Semaphore>,
    command_windows: Arc<crate::execution::WorkspaceWindows>,
    session_sync: std::sync::Mutex<crate::session_sync::SessionSync>,
}
impl Service {
    pub async fn open(root: &Path) -> Result<Arc<Self>> {
        let store = Store::open(root).await?;
        Ok(Arc::new(Self {
            files: Default::default(),
            workspace_text_streams: Arc::new(Semaphore::new(MAX_WORKSPACE_TEXT_STREAMS)),
            command_windows: Default::default(),
            session_sync: Default::default(),
            profiles: crate::profiles::Profiles::new(store.clone()),
            store,
            root: root.into(),
            executions: Mutex::new(HashMap::new()),
            shutting_down: AtomicBool::new(false),
            shutdown_signal: Notify::new(),
            build_id: crate::installation::build_id()?,
        }))
    }
    pub(crate) fn validate(&self, call: &Call) -> Result<()> {
        if call.protocol != VERSION {
            return Err(Fault::new(
                "PROTOCOL_MISMATCH",
                "client and execution service versions differ",
            ));
        }
        if call
            .expected_identity
            .as_ref()
            .is_some_and(|id| id != &self.store.identity)
        {
            return Err(Fault::new(
                "REMOTE_IDENTITY_CHANGED",
                "execution environment identity changed",
            ));
        }
        if call.profile.is_empty()
            || call.profile.len() > 256
            || call.profile.chars().any(char::is_control)
        {
            return Err(Fault::new("INVALID_PROFILE", "invalid environment owner"));
        }
        Ok(())
    }
    pub async fn dispatch(self: &Arc<Self>, call: &Call) -> Result<Value> {
        self.validate(call)?;
        match &call.request {
            Request::WorkspaceFiles {
                workspace,
                expected_root,
                operation,
            } => {
                let service = self.clone();
                let owner = call.profile.clone();
                let workspace = workspace.clone();
                let expected_root = expected_root.clone();
                let operation = operation.clone();
                tokio::task::spawn_blocking(move || {
                    let mut files = service
                        .files
                        .lock()
                        .checked("FILE_SERVICE", "File service is unavailable.")?;
                    if matches!(operation, FileRequest::BeginWrite { .. }) {
                        service.check_accepting_work()?;
                    }
                    let _file_write = match operation {
                        FileRequest::CommitWrite { .. }
                        | FileRequest::CreateDirectory { .. }
                        | FileRequest::Rename { .. }
                        | FileRequest::Remove { .. }
                        | FileRequest::RemoveTree { .. }
                        | FileRequest::GitWorktreeAdd { .. } => std::fs::canonicalize(&workspace)
                            .ok()
                            .and_then(|path| service.command_windows.enter(&path)),
                        _ => None,
                    };
                    files.dispatch(&owner, &workspace, expected_root.as_ref(), &operation)
                })
                .await
                .map_err(|_| Fault::new("FILE_SERVICE", "File service stopped."))?
            }
            Request::Hello => encode(Hello {
                protocol: VERSION,
                identity: self.store.identity.clone(),
                home: std::env::var("HOME").unwrap_or_default(),
                user: std::env::var("USER").unwrap_or_default(),
                hostname: nix::unistd::gethostname()
                    .ok()
                    .and_then(|name| name.into_string().ok())
                    .map(|name| name.trim().to_owned())
                    .filter(|name| !name.is_empty()),
                version: env!("CARGO_PKG_VERSION").into(),
                capabilities: vec![
                    remote_codex_protocol::WORKSPACE_FILES_CAPABILITY.into(),
                    remote_codex_protocol::WORKSPACE_TEXT_STREAM_CAPABILITY.into(),
                    remote_codex_protocol::WORKSPACE_TAIL_CAPABILITY.into(),
                    remote_codex_protocol::WORKSPACE_SEARCH_CAPABILITY.into(),
                    remote_codex_protocol::WORKSPACE_GIT_CAPABILITY.into(),
                    remote_codex_protocol::WORKSPACE_GIT_WORKTREE_CAPABILITY.into(),
                    remote_codex_protocol::WORKSPACE_REMOVE_RECURSIVE_CAPABILITY.into(),
                    remote_codex_protocol::transfer::CAPABILITY.into(),
                    remote_codex_protocol::COMMAND_APPROVAL_CAPABILITY.into(),
                    remote_codex_protocol::SESSION_PERMISSIONS_CAPABILITY.into(),
                    remote_codex_protocol::SANDBOXED_CHANNEL_CAPABILITY.into(),
                    remote_codex_protocol::SHELL_CHANGES_CAPABILITY.into(),
                    remote_codex_protocol::IDLE_RETIREMENT_CAPABILITY.into(),
                    remote_codex_protocol::UPDATE_FENCE_CAPABILITY.into(),
                    remote_codex_protocol::CLUSTER_STORAGE_CAPABILITY.into(),
                    remote_codex_protocol::EXECUTION_RECOVERY_CAPABILITY.into(),
                    remote_codex_protocol::REMOTE_SKILLS_CAPABILITY.into(),
                    remote_codex_protocol::BACKGROUND_JOBS_CAPABILITY.into(),
                    remote_codex_protocol::SESSION_SYNC_CAPABILITY.into(),
                ],
                build_id: self.build_id.clone(),
                service_instance: self.store.instance.clone(),
                boot_id: self.store.boot_id.clone(),
            }),
            Request::InspectExecution { channel } => {
                encode(self.store.inspect_execution(&call.profile, channel).await?)
            }
            Request::PrepareUpdate => {
                for execution in self.executions.lock().await.values() {
                    let _ = execution.send(Input::RetireIdle);
                }
                Ok(json!({}))
            }
            Request::StopForUpdate => {
                let mut executions = self.executions.lock().await;
                executions.retain(|_, execution| execution.alive.load(Ordering::Acquire));
                if !executions.is_empty() {
                    return Err(Fault::new(
                        "SERVICE_UPDATE_BUSY",
                        "Execution is active. Retry after active sessions finish.",
                    ));
                }
                let mut files = self
                    .files
                    .lock()
                    .checked("FILE_SERVICE", "File service is unavailable.")?;
                let mut sync = self
                    .session_sync
                    .lock()
                    .checked("SESSION_SYNC", "session sync is unavailable")?;
                let active_stages = files.has_active_stages();
                let active_uploads = sync.has_active_uploads();
                if active_stages || active_uploads {
                    return Err(Fault::new(
                        "SERVICE_UPDATE_BUSY",
                        "An upload or session sync is in progress. Retry shortly.",
                    ));
                }
                self.begin_shutdown();
                Ok(json!({}))
            }
            Request::Configure(config) => {
                self.profiles
                    .configure(&call.profile, config.clone())
                    .await?;
                Ok(json!({"revision":config.revision}))
            }
            Request::Workspace { path } => {
                let (path, root) = workspace_identity(path).await?;
                Ok(json!({"path":path,"root":root}))
            }
            Request::ListRemoteSkills { workspace } => {
                encode(crate::remote_skills::list(workspace.as_deref()).await?)
            }
            Request::RemoteUserConfig => encode(crate::remote_skills::user_config().await?),
            Request::ListSyncedSessions { .. }
            | Request::BeginSyncPush { .. }
            | Request::WriteSyncChunk { .. }
            | Request::CommitSyncPush { .. }
            | Request::CancelSyncPush { .. }
            | Request::ReadSyncChunk { .. } => {
                let service = self.clone();
                let owner = call.profile.clone();
                let request = call.request.clone();
                tokio::task::spawn_blocking(move || {
                    let mut sync = service
                        .session_sync
                        .lock()
                        .checked("SESSION_SYNC", "session sync is unavailable")?;
                    if matches!(request, Request::BeginSyncPush { .. }) {
                        service.check_accepting_work()?;
                    }
                    sync.dispatch(&owner, &request)
                })
                .await
                .checked("SESSION_SYNC", "session sync worker stopped")?
            }
            Request::ProjectConfig { path } => {
                let workspace = canonical_directory(path).await?;
                let config = Path::new(&workspace).join(".codex/config.toml");
                if !config.exists() {
                    return Ok(json!({"path":workspace,"config":null}));
                }
                let actual = tokio::fs::canonicalize(&config)
                    .await
                    .checked("PROJECT_CONFIG", "cannot inspect project config")?;
                if !actual.starts_with(&workspace)
                    || actual
                        .metadata()
                        .checked("PROJECT_CONFIG", "cannot inspect project config")?
                        .len()
                        > 256 * 1024
                {
                    return Err(Fault::new(
                        "PROJECT_CONFIG",
                        "project config escapes workspace or exceeds 256 KiB",
                    ));
                }
                let text = tokio::fs::read_to_string(actual)
                    .await
                    .checked("PROJECT_CONFIG", "cannot read project MCP configuration")?;
                Ok(json!({"path":workspace,"config":text}))
            }
            Request::PrepareSkill { digest, files } => {
                crate::skills::prepare(&self.root, digest, files).await
            }
            Request::CommitSkill { stage, digest } => {
                crate::skills::commit(&self.root, stage, digest).await
            }
            Request::OpenExecution {
                channel,
                runtime: selected,
                revision,
                mcp,
            }
            | Request::OpenSandboxedExecution {
                channel,
                runtime: selected,
                revision,
                mcp,
            }
            | Request::OpenWorkspaceExecution {
                channel,
                runtime: selected,
                revision,
                mcp,
                ..
            } => {
                let (require_sandbox, workspace) = match &call.request {
                    Request::OpenWorkspaceExecution {
                        workspace,
                        require_sandbox,
                        ..
                    } => (
                        *require_sandbox,
                        canonical_directory(workspace).await.ok().map(PathBuf::from),
                    ),
                    Request::OpenSandboxedExecution { .. } => (true, None),
                    _ => (false, None),
                };
                uuid::Uuid::parse_str(channel)
                    .map_err(|_| Fault::new("INVALID_EXECUTION", "invalid execution identity"))?;
                let mut executions = self.executions.lock().await;
                self.check_accepting_work()?;
                executions.retain(|_, v| v.alive.load(Ordering::Acquire));
                if let Some(owner) = self.store.channel_owner(channel).await? {
                    if owner != call.profile {
                        return Err(Fault::new(
                            "EXECUTION_DENIED",
                            "execution belongs to another owner",
                        ));
                    }
                    if let Some(execution) = executions.get(channel) {
                        if execution.runtime != *selected
                            || execution.workspace != workspace
                            || (require_sandbox && execution.unrestricted)
                        {
                            return Err(Fault::new(
                                "EXECUTION_CONFLICT",
                                "execution channel already uses different runtime settings",
                            ));
                        }
                        return Ok(json!({"channel":channel}));
                    }
                    return Err(Fault::unknown(
                        "previous execution backend stopped; create a new execution channel",
                    ));
                }
                if executions.len() >= 64 {
                    return Err(Fault::new(
                        "CAPACITY_EXCEEDED",
                        "too many active execution channels",
                    ));
                }
                let (mut runtime, updates) = self.profiles.snapshot(&call.profile).await?;
                if runtime.config.revision != *revision {
                    return Err(Fault::new(
                        "REVISION_CONFLICT",
                        "environment configuration changed before execution",
                    ));
                }
                if mcp.len() > 64
                    || mcp
                        .iter()
                        .any(|cmd| cmd.argv.is_empty() || !Path::new(&cmd.cwd).is_absolute())
                {
                    return Err(Fault::new("INVALID_MCP", "invalid authorized MCP command"));
                }
                runtime.unrestricted &= !require_sandbox;
                runtime.mcp = mcp.clone();
                runtime.shell_workspace = workspace.map(|root| crate::execution::ShellWorkspace {
                    root,
                    windows: self.command_windows.clone(),
                });
                let execution = Execution::start(
                    &self.root,
                    channel,
                    &call.profile,
                    runtime,
                    selected,
                    updates,
                    self.store.clone(),
                )
                .await?;
                executions.insert(channel.clone(), execution);
                Ok(json!({"channel":channel}))
            }
            Request::DetachExecution { channel } => {
                self.execution(&call.profile, channel).await?.detach()?;
                Ok(json!({}))
            }
            Request::Jobs { thread } => {
                encode(self.store.jobs(&call.profile, thread.as_deref()).await?)
            }
            Request::JobsPage {
                thread,
                state,
                limit,
                cursor,
            } => encode(
                self.store
                    .jobs_page(
                        &call.profile,
                        thread.as_deref(),
                        state.as_deref(),
                        *limit,
                        cursor.as_deref(),
                    )
                    .await?,
            ),
            Request::JobOutput { id, after } => {
                self.store.job_output(&call.profile, id, *after).await
            }
            Request::CancelJob { id } => self.cancel_job(&call.profile, id).await,
            Request::Transfer { .. }
            | Request::AttachExecution { .. }
            | Request::WorkspaceText { .. } => Err(Fault::new(
                "INVALID_REQUEST",
                "request requires a streaming connection",
            )),
        }
    }
    pub(crate) async fn execution(&self, profile: &str, channel: &str) -> Result<Arc<Execution>> {
        if self.store.channel_owner(channel).await?.as_deref() != Some(profile) {
            return Err(Fault::new(
                "EXECUTION_DENIED",
                "execution does not belong to this environment",
            ));
        }
        self.executions
            .lock()
            .await
            .get(channel)
            .cloned()
            .ok_or_else(|| Fault::unknown("execution backend is no longer available"))
    }
    pub fn begin_shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
    }
    pub(crate) fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::Acquire)
    }
    pub(crate) fn check_accepting_work(&self) -> Result<()> {
        if self.is_shutting_down() {
            return Err(Fault::new(
                "SERVICE_UPDATE_BUSY",
                "Service update is in progress.",
            ));
        }
        Ok(())
    }
    pub(crate) fn trigger_shutdown(&self) {
        self.shutdown_signal.notify_one();
    }
    pub async fn shutdown_notified(&self) {
        self.shutdown_signal.notified().await;
    }
    pub async fn shutdown(&self) {
        for execution in self.executions.lock().await.values() {
            execution.stop();
        }
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(4);
        while tokio::time::Instant::now() < deadline {
            if self
                .executions
                .lock()
                .await
                .values()
                .all(|e| !e.alive.load(Ordering::Acquire))
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        self.store.pool.close().await;
    }
    pub async fn serve(self: Arc<Self>, listener: tokio::net::UnixListener) -> Result<()> {
        let permits = Arc::new(tokio::sync::Semaphore::new(64));
        loop {
            let (stream, _) = listener
                .accept()
                .await
                .checked("CONNECTION_FAILED", "cannot accept execution client")?;
            let Ok(permit) = permits.clone().try_acquire_owned() else {
                continue;
            };
            let service = self.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let _ = crate::frontend::connection(service, stream).await;
            });
        }
    }
}
fn encode(value: impl serde::Serialize) -> Result<Value> {
    serde_json::to_value(value).checked("PROTOCOL_ERROR", "cannot encode execution result")
}

#[cfg(test)]
mod tests {
    use super::Service;
    use remote_codex_protocol::RemoteConfig;

    #[tokio::test]
    async fn a_new_snapshot_reads_the_revision_committed_by_another_service()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let state = root.path().join("state");
        let first = Service::open(&state).await?;
        let second = Service::open(&state).await?;
        let before = RemoteConfig {
            revision: 1,
            values: [("background".into(), "true".into())].into(),
        };
        let after = RemoteConfig {
            revision: 2,
            values: [("background".into(), "false".into())].into(),
        };
        first.profiles.configure("profile", before).await?;
        let (_, earlier_updates) = first.profiles.snapshot("profile").await?;
        assert!(earlier_updates.borrow().background);
        second.profiles.configure("profile", after).await?;
        let (runtime, updates) = first.profiles.snapshot("profile").await?;
        assert_eq!(runtime.config.revision, 2);
        assert!(!runtime.background);
        assert!(!updates.borrow().background);
        assert!(!earlier_updates.borrow().background);
        Ok(())
    }
}
