mod actor;
mod changes;
mod operations;
mod policy;
mod runtime;
mod snapshot;

pub(crate) use changes::{ShellWorkspace, WorkspaceWindows};

use crate::{Result, config::Runtime, paths, storage::Store};
use remote_codex_adapter::executor::Executor;
use remote_codex_protocol::Fault;
use serde_json::Value;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tokio::sync::{Notify, mpsc, oneshot, watch};

pub(crate) enum Input {
    Execute {
        operation: String,
        message: Value,
        replay: bool,
        approval: Option<Box<remote_codex_protocol::CommandApproval>>,
        permissions: Option<Box<remote_codex_protocol::SessionPermissions>>,
    },
    TerminateProcess {
        process_id: String,
        job_id: String,
        reply: oneshot::Sender<Result<()>>,
    },
    Touch,
    Detached,
    RetireIdle,
    Disconnected,
}

pub(crate) struct Execution {
    pub(crate) runtime: remote_codex_protocol::ExecutionRuntime,
    pub(crate) workspace: Option<std::path::PathBuf>,
    pub(crate) unrestricted: bool,
    sender: mpsc::Sender<Input>,
    stop: watch::Sender<()>,
    pub(crate) changed: Notify,
    pub(crate) alive: AtomicBool,
    pub(crate) epoch: AtomicU64,
}

impl Execution {
    pub(crate) async fn start(
        root: &Path,
        id: &str,
        profile: &str,
        mut runtime: Runtime,
        selected: &remote_codex_protocol::ExecutionRuntime,
        updates: tokio::sync::watch::Receiver<crate::profiles::LiveSettings>,
        store: Store,
    ) -> Result<Arc<Self>> {
        let program = runtime::resolve(root, selected, runtime.codex_path.as_deref()).await?;
        if let Some(directory) = runtime
            .codex_path
            .as_deref()
            .and_then(remote_codex_core::path::executable_directory)
        {
            let path = runtime
                .env
                .entry("PATH".into())
                .or_insert_with(|| std::env::var("PATH").unwrap_or_default());
            if !path.is_empty() {
                path.insert(0, ':');
            }
            path.insert_str(0, directory);
        }
        let home = root.join("executors").join(id);
        paths::private(&home)?;
        let backend = Executor::start(&program, &home, &runtime.env).await?;
        store
            .create_channel(id, profile, runtime.config.revision)
            .await?;
        let (sender, receiver) = mpsc::channel(64);
        let (stop, stopping) = watch::channel(());
        let execution = Arc::new(Self {
            runtime: selected.clone(),
            workspace: runtime
                .shell_workspace
                .as_ref()
                .map(|workspace| workspace.root.clone()),
            unrestricted: runtime.unrestricted,
            sender,
            stop,
            changed: Notify::new(),
            alive: AtomicBool::new(true),
            epoch: AtomicU64::new(0),
        });
        let weak = Arc::downgrade(&execution);
        let id = id.to_owned();
        let profile = profile.to_owned();
        tokio::spawn(async move {
            actor::run(
                (&id, &profile),
                runtime,
                updates,
                store,
                backend,
                (receiver, stopping),
                &weak,
            )
            .await;
            if let Some(handle) = weak.upgrade() {
                handle.alive.store(false, Ordering::Release);
                handle.changed.notify_waiters();
            }
        });
        Ok(execution)
    }
    pub(crate) fn send(&self, input: Input) -> Result<()> {
        if !self.alive.load(Ordering::Acquire) {
            return Err(stopped());
        }
        self.sender.try_send(input).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => {
                Fault::new("EXECUTION_BUSY", "execution request queue is full")
            }
            mpsc::error::TrySendError::Closed(_) => stopped(),
        })
    }

    pub(crate) async fn send_with_backpressure(&self, input: Input) -> Result<()> {
        if !self.alive.load(Ordering::Acquire) {
            return Err(stopped());
        }
        self.sender.send(input).await.map_err(|_| stopped())
    }

    pub(crate) fn stop(&self) {
        self.stop.send_replace(());
    }
}

pub(crate) fn job_unavailable() -> Fault {
    Fault::new(
        "JOB_UNAVAILABLE",
        "the job's execution backend is unavailable",
    )
}

pub(crate) fn job_not_running() -> Fault {
    Fault::new("JOB_NOT_RUNNING", "only an active job can be cancelled")
}

fn stopped() -> Fault {
    Fault::unknown("execution backend stopped; open a new local runtime to continue")
}

pub(crate) struct Attachment(pub(crate) Arc<Execution>, pub(crate) u64);
impl Drop for Attachment {
    fn drop(&mut self) {
        if self.0.epoch.load(Ordering::Acquire) == self.1 {
            let _ = self.0.send(Input::Disconnected);
        }
    }
}
