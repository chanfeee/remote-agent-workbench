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
use tokio::sync::{Notify, mpsc, watch};

pub(crate) enum Input {
    Execute {
        operation: String,
        message: Value,
        replay: bool,
        approval: Option<Box<remote_codex_protocol::CommandApproval>>,
        permissions: Option<Box<remote_codex_protocol::SessionPermissions>>,
    },
    Touch(u64),
    Detached(u64),
    RetireIdle,
    Disconnected(u64),
}

pub(crate) struct Execution {
    pub(crate) runtime: remote_codex_protocol::ExecutionRuntime,
    pub(crate) workspace: Option<std::path::PathBuf>,
    pub(crate) unrestricted: bool,
    pub(crate) workspace_read: Option<crate::workspace_read::LaunchBinding>,
    sender: mpsc::Sender<Input>,
    stop: watch::Sender<()>,
    input: remote_codex_adapter::executor::ExecutorInput,
    jobs: operations::ActiveJobs,
    disconnected_at: watch::Sender<Option<tokio::time::Instant>>,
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
        let (disconnected_at, transport) = watch::channel(None);
        let jobs = operations::ActiveJobs::default();
        let execution = Arc::new(Self {
            runtime: selected.clone(),
            workspace: runtime
                .shell_workspace
                .as_ref()
                .map(|workspace| workspace.root.clone()),
            unrestricted: runtime.unrestricted,
            workspace_read: runtime.workspace_read.clone(),
            sender,
            stop,
            input: backend.input(),
            jobs: jobs.clone(),
            disconnected_at,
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
                (receiver, stopping, jobs, transport),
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

    pub(crate) fn begin_attachment(&self) -> u64 {
        let mut epoch = 0;
        self.disconnected_at.send_if_modified(|disconnected| {
            // Use the same lock as expiry so a replacement attachment and its
            // predecessor's deadline cannot both win the transition.
            epoch = self.epoch.fetch_add(1, Ordering::AcqRel) + 1;
            disconnected.take().is_some()
        });
        epoch
    }

    pub(crate) fn note_disconnection(&self, epoch: u64) -> bool {
        self.disconnected_at.send_if_modified(|disconnected| {
            if self.epoch.load(Ordering::Acquire) != epoch || disconnected.is_some() {
                return false;
            }
            *disconnected = Some(tokio::time::Instant::now());
            true
        })
    }

    pub(crate) fn detach(&self) -> Result<()> {
        let epoch = self.epoch.load(Ordering::Acquire);
        self.note_disconnection(epoch);
        self.send(Input::Detached(epoch))
    }

    fn expire_foreground(&self, disconnected_at: tokio::time::Instant) -> bool {
        let mut expired = false;
        self.disconnected_at.send_if_modified(|state| {
            if *state == Some(disconnected_at) {
                self.alive.store(false, Ordering::Release);
                expired = true;
            }
            false
        });
        expired
    }

    pub(crate) async fn cancel_job(&self, process: &str, job: &str) -> Result<()> {
        if !self.alive.load(Ordering::Acquire) {
            return Err(job_unavailable());
        }
        // Keep the job binding stable until this native control frame is sent.
        // Persisting another operation's response need not hold up cancellation.
        let jobs = self.jobs.read().await;
        if jobs.start_pending(process) {
            return Err(Fault::new(
                "EXECUTION_BUSY",
                "the native process is starting; retry cancellation",
            ));
        }
        if !jobs.can_cancel(process, job) {
            return Err(job_not_running());
        }
        if actor::terminate_process(&self.input, process, "cancel")
            .await
            .is_err()
        {
            self.stop();
            return Err(job_unavailable());
        }
        Ok(())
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
        if self.0.note_disconnection(self.1) {
            let _ = self.0.send(Input::Disconnected(self.1));
        }
    }
}
