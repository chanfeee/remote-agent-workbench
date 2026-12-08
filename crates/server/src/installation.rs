//! Replace an idle supervisor without changing its persisted installation identity.
use crate::{
    Checked, Result, paths,
    service::{UPDATE_EXECUTION_BUSY, UPDATE_TRANSFER_BUSY},
    storage::{
        preflight::{dotlock_hint, guard_dotfile_journal, sqlite_fault},
        sqlite_lock_contention, sqlite_options, sqlite_options_for_fs,
    },
};
use nix::{
    errno::Errno,
    fcntl::{Flock, FlockArg},
    sys::signal::{Signal, kill},
    unistd::Pid,
};
use remote_codex_protocol::{
    CLUSTER_STORAGE_CAPABILITY, Fault, Hello, IDLE_RETIREMENT_CAPABILITY, Request, ServiceActivity,
    UPDATE_FENCE_CAPABILITY,
};
use sha2::{Digest, Sha256};
use sqlx::{
    Connection, Sqlite, SqliteConnection, Transaction,
    sqlite::{SqliteConnectOptions, SqliteLockingMode},
};
use std::{fs::File, path::Path, time::Duration};
use tokio::time::Instant;

mod handshake;
mod process;
pub use handshake::ready;

pub fn build_id() -> Result<String> {
    let path =
        std::env::current_exe().checked("SERVICE_BUILD", "cannot locate service executable")?;
    let bytes = std::fs::read(path).checked("SERVICE_BUILD", "cannot read service executable")?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

pub enum Preparation {
    Ready,
    Start(Option<String>),
    Waiting(ServiceActivity),
}

enum IdleCheck {
    Idle {
        identity: String,
        _host_lock: Option<Flock<File>>,
        _legacy_lock: Option<Flock<File>>,
    },
    Busy(ServiceActivity),
}

pub async fn prepare(root: &Path, socket: &Path, build: &str) -> Result<Preparation> {
    prepare_with_startup_check(root, socket, build, || Ok(())).await
}

/// Validate startup resources before asking a running supervisor to retire.
pub async fn prepare_with_startup_check(
    root: &Path,
    socket: &Path,
    build: &str,
    check: impl FnOnce() -> Result<()>,
) -> Result<Preparation> {
    let Some(mut stream) = handshake::connect(socket).await? else {
        return Ok(Preparation::Start(None));
    };
    let credentials = stream
        .peer_cred()
        .checked("SERVICE_UPDATE", "cannot verify running service")?;
    let hello = match handshake::hello(&mut stream).await {
        Ok(hello) if hello.build_id == build => return Ok(Preparation::Ready),
        Ok(hello) => Some(hello),
        Err(error) if error.code == "PROTOCOL_MISMATCH" => None,
        Err(error) => return Err(error),
    };
    let pid = credentials.pid().ok_or_else(|| {
        Fault::new(
            "SERVICE_UPDATE",
            "automatic service replacement requires Linux peer process credentials",
        )
    })?;
    let startup_error = check().err();
    let (options, is_cluster_fs) = sqlite_options(root);
    let (retirement_budget, poll_interval) = if is_cluster_fs {
        (Duration::from_secs(6), Duration::from_millis(250))
    } else {
        (Duration::from_secs(2), Duration::from_millis(100))
    };
    let retirement_deadline = if startup_error.is_none()
        && let Some(hello) = hello.as_ref().filter(|hello| {
            hello
                .capabilities
                .iter()
                .any(|c| c == IDLE_RETIREMENT_CAPABILITY)
        }) {
        let mut stream = handshake::connect(socket).await?.ok_or_else(|| {
            Fault::new(
                "SERVICE_UPDATE",
                "running service stopped before idle cleanup",
            )
        })?;
        handshake::call(&mut stream, Request::PrepareUpdate, Some(&hello.identity)).await?;
        let deadline = Instant::now() + retirement_budget;
        if is_cluster_fs {
            // Give the retiring supervisor a chance to acquire SQLite's dotlock first.
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        Some(deadline)
    } else {
        if hello.is_none() {
            process::verify(root, pid)?;
        }
        None
    };
    let mut last_waiting = None;
    loop {
        if let (Some(deadline), Some(activity)) = (retirement_deadline, last_waiting)
            && Instant::now() >= deadline
        {
            return Ok(Preparation::Waiting(activity));
        }
        let result = replace_idle(
            root,
            socket,
            hello.as_ref(),
            pid,
            startup_error.as_ref(),
            (options.clone(), is_cluster_fs),
            retirement_deadline,
        )
        .await;
        let preparation = match (result, last_waiting) {
            (Err(error), Some(activity)) if error.code == "SERVICE_UPDATE_BUSY" => {
                return Ok(Preparation::Waiting(activity));
            }
            (result, _) => result?,
        };
        match (retirement_deadline, preparation) {
            (Some(deadline), Preparation::Waiting(activity))
                if activity.channels > 0 && activity.transfers == 0 =>
            {
                last_waiting = Some(activity);
                tokio::time::sleep_until((Instant::now() + poll_interval).min(deadline)).await;
            }
            (_, preparation) => return Ok(preparation),
        }
    }
}

async fn replace_idle(
    root: &Path,
    socket: &Path,
    hello: Option<&Hello>,
    pid: i32,
    startup_error: Option<&Fault>,
    (options, is_cluster_fs): (SqliteConnectOptions, bool),
    retirement_deadline: Option<Instant>,
) -> Result<Preparation> {
    let database = root.join("execution.sqlite3");
    std::fs::symlink_metadata(&database)
        .checked("SERVICE_UPDATE", "cannot inspect installation database")?;
    let _database_file = paths::file(&database)?;
    if is_cluster_fs {
        guard_dotfile_journal(&database)?;
    }
    let mut options = options.locking_mode(SqliteLockingMode::Normal);
    let mut fallback = is_cluster_fs.then(|| sqlite_options_for_fs(false));
    let fence = hello.filter(|hello| {
        hello
            .capabilities
            .iter()
            .any(|c| c == UPDATE_FENCE_CAPABILITY)
    });
    loop {
        if let Some(deadline) = retirement_deadline {
            options = options.busy_timeout(deadline.saturating_duration_since(Instant::now()));
        }
        let connected = SqliteConnection::connect_with(&options.filename(&database)).await;
        let (code, message, error) = match connected {
            Ok(mut connection) => {
                let replacement = match connection.begin_with("BEGIN IMMEDIATE").await {
                    Ok(tx) => Ok(inspect_idle(
                        root,
                        hello,
                        pid,
                        is_cluster_fs,
                        fence.is_some(),
                        startup_error,
                        tx,
                    )
                    .await),
                    Err(error) => Err(error),
                };
                let closed = connection.close().await;
                match replacement {
                    Ok(result) => {
                        let idle = result?;
                        closed.checked("SERVICE_UPDATE", "cannot close service inspection")?;
                        return match idle {
                            IdleCheck::Busy(activity) => Ok(Preparation::Waiting(activity)),
                            IdleCheck::Idle {
                                identity,
                                _host_lock,
                                _legacy_lock,
                            } => finish_replacement(socket, fence, pid, identity).await,
                        };
                    }
                    Err(error) if sqlite_lock_contention(&error) => (
                        "SERVICE_UPDATE_BUSY",
                        "service is busy; retry after active sessions finish",
                        error,
                    ),
                    Err(error) => ("SERVICE_UPDATE", "cannot begin service inspection", error),
                }
            }
            Err(error) => ("SERVICE_UPDATE", "cannot inspect service activity", error),
        };
        let hint = is_cluster_fs
            .then(|| dotlock_hint(&database, &error))
            .flatten();
        let fault = sqlite_fault(code, message, error, hint.as_deref());
        if hint.is_some() {
            // The default VFS cannot honor the dotlock held by another connection.
            return Err(fault);
        }
        if retirement_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err(fault);
        }
        // A running legacy WAL supervisor requires the default VFS for shared memory.
        options = fallback.take().ok_or(fault)?;
    }
}

async fn inspect_idle(
    root: &Path,
    hello: Option<&Hello>,
    pid: i32,
    is_cluster_fs: bool,
    fenced: bool,
    startup_error: Option<&Fault>,
    mut tx: Transaction<'_, Sqlite>,
) -> Result<IdleCheck> {
    let application: i64 = sqlx::query_scalar("PRAGMA application_id")
        .fetch_one(&mut *tx)
        .await
        .checked("SERVICE_UPDATE", "cannot inspect database identity")?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *tx)
        .await
        .checked("SERVICE_UPDATE", "cannot inspect database version")?;
    // The known pre-runtime-selection installation has schema 2. A protocol
    // rejection from any other schema must not trigger an assumed downgrade.
    if application != 0x52435356 || !matches!(version, 2 | 3) || (hello.is_none() && version != 2) {
        return Err(Fault::new(
            "UNSUPPORTED_SCHEMA",
            "running service is not a supported upgrade source",
        ));
    }
    let stored: String = sqlx::query_scalar("SELECT id FROM identity WHERE singleton=1")
        .fetch_one(&mut *tx)
        .await
        .checked(
            "SERVICE_UPDATE",
            "cannot inspect stored installation identity",
        )?;
    if hello.is_some_and(|hello| stored != hello.identity) {
        return Err(Fault::new(
            "SERVICE_UPDATE",
            "installation identity changed during update",
        ));
    }
    let instance = hello
        .map(|hello| hello.service_instance.as_str())
        .filter(|instance| !instance.is_empty());
    let (channels, jobs, pending_ops): (i64, i64, i64) = sqlx::query_as(
        "SELECT
            (SELECT count(*) FROM execution_channels
             WHERE state='running' AND (?1 IS NULL OR service_instance=?1)),
            (SELECT count(*) FROM jobs WHERE state IN ('starting','running')
             AND NOT EXISTS (
                 SELECT 1 FROM execution_channels
                 WHERE id=jobs.channel
                   AND (
                       state<>'running'
                       OR (?1 IS NOT NULL AND service_instance<>'' AND service_instance<>?1)
                   )
             )),
            (SELECT count(*) FROM operations WHERE result IS NULL AND EXISTS (
                 SELECT 1 FROM execution_channels
                 WHERE id=substr(operations.id,1,instr(operations.id,'/')-1)
                   AND state='running' AND (?1 IS NULL OR service_instance=?1)
             ))",
    )
    .bind(instance)
    .fetch_one(&mut *tx)
    .await
    .checked("SERVICE_UPDATE", "cannot inspect active execution")?;
    let host_transfer = paths::host_transfer_lock(&paths::socket(root)?);
    let (_host_lock, host_busy) = lock_transfer(&host_transfer, false)?;
    let (_legacy_lock, legacy_busy) = lock_transfer(&root.join("transfer.lock"), true)?;
    let transfers = i64::from(host_busy || legacy_busy);
    let legacy_cluster_service = is_cluster_fs
        && hello.is_some_and(|h| {
            !h.capabilities
                .iter()
                .any(|c| c == CLUSTER_STORAGE_CAPABILITY)
        });
    if channels != 0 || jobs != 0 || transfers != 0 {
        let activity = ServiceActivity {
            channels,
            jobs,
            transfers,
        };
        if legacy_cluster_service {
            // A legacy service may be unable to persist retirement on this filesystem.
            if transfers != 0
                || ((jobs != 0 || pending_ops != 0) && process::has_child_processes(pid))
            {
                return Err(activity.fault());
            }
        } else if hello.is_none() {
            return Err(activity.fault());
        } else {
            return Ok(IdleCheck::Busy(activity));
        }
    }
    if let Some(error) = startup_error {
        return Err(error.clone());
    }
    if !fenced {
        if hello.is_none() {
            process::verify(root, pid)?;
        }
        kill(Pid::from_raw(pid), Signal::SIGTERM)
            .checked("SERVICE_UPDATE", "cannot stop idle service")?;
    }
    // Shutdown can still need the SQLite write lock, including on the legacy signal path.
    tx.commit()
        .await
        .checked("SERVICE_UPDATE", "cannot finish idle service inspection")?;
    Ok(IdleCheck::Idle {
        identity: stored,
        _host_lock,
        _legacy_lock,
    })
}

async fn finish_replacement(
    socket: &Path,
    fence: Option<&Hello>,
    pid: i32,
    identity: String,
) -> Result<Preparation> {
    if let Some(hello) = fence {
        let mut stream = handshake::connect(socket).await?.ok_or_else(|| {
            Fault::new(
                "SERVICE_UPDATE",
                "running service stopped before update fence",
            )
        })?;
        let peer = stream
            .peer_cred()
            .checked("SERVICE_UPDATE", "cannot verify running service")?;
        if peer.pid() != Some(pid) {
            return Err(Fault::new(
                "SERVICE_UPDATE",
                "running service changed during update",
            ));
        }
        match handshake::call(&mut stream, Request::StopForUpdate, Some(&hello.identity)).await {
            Ok(_) => {}
            Err(error) if error.code == "SERVICE_UPDATE_BUSY" => {
                let (channels, transfers) = match error.message.as_str() {
                    UPDATE_EXECUTION_BUSY => (1, 0),
                    UPDATE_TRANSFER_BUSY => (0, 1),
                    _ => return Err(error),
                };
                return Ok(Preparation::Waiting(ServiceActivity {
                    channels,
                    jobs: 0,
                    transfers,
                }));
            }
            Err(error) => return Err(error),
        }
    }
    let pid = Pid::from_raw(pid);
    let lock_path = paths::host_lock(socket);
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        // A legacy daemon may hold only the shared installation lock.
        if kill(pid, None) == Err(Errno::ESRCH) {
            let file = paths::file(&lock_path)?;
            match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
                Ok(_lock) => return Ok(Preparation::Start(Some(identity))),
                Err((_, Errno::EAGAIN)) => {}
                Err((_, error)) => {
                    return Err(Fault::new(
                        "SERVICE_UPDATE",
                        &format!("cannot lock remote service installation ({error})"),
                    ));
                }
            }
        }
        if Instant::now() >= deadline {
            return Err(Fault::new(
                "SERVICE_UPDATE",
                "idle service did not stop; retry before opening a session",
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn lock_transfer(path: &Path, legacy: bool) -> Result<(Option<Flock<File>>, bool)> {
    match Flock::lock(paths::file(path)?, FlockArg::LockExclusiveNonblock) {
        Ok(lock) => Ok((Some(lock), false)),
        Err((_, Errno::EAGAIN)) => Ok((None, true)),
        Err((_, Errno::ENOSYS | Errno::EOPNOTSUPP | Errno::ENOLCK)) if legacy => Ok((None, false)),
        Err((_, error)) => Err(Fault::new(
            "SERVICE_UPDATE",
            &format!("cannot inspect active transfers ({error})"),
        )),
    }
}
