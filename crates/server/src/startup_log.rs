use remote_codex_protocol::Fault;
use remote_codex_server::{Result, paths};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const STARTUP_LOG_BYTES: u64 = 8192;

pub(super) struct StartupLog {
    pub(super) id: Uuid,
    path: PathBuf,
    reader: File,
    storage: Storage,
}

enum Storage {
    Dedicated { index: Result<File>, started: bool },
    Shared { dedicated_error: Fault },
}

impl StartupLog {
    pub(super) fn open(root: &Path) -> Result<(Self, File, File)> {
        let id = Uuid::new_v4();
        let history = root.join("service.log");
        let attempt = root.join("startup-logs").join(format!("{id}.log"));
        let (path, (reader, stdout, stderr), storage) = match open_dedicated(root, &attempt) {
            Ok(handles) => (
                attempt,
                handles,
                Storage::Dedicated {
                    index: open_shared(&history),
                    started: false,
                },
            ),
            Err(dedicated_error) => {
                let handles = open_shared(&history)
                    .and_then(|file| clone_handles(file).map_err(|error| io_fault("shared log", error)))
                    .map_err(|shared_error| {
                        Fault::new(
                            "SERVICE_ERROR",
                            &format!(
                                "No private startup log is available. Dedicated log: {}. Shared service.log: {}.",
                                dedicated_error.message, shared_error.message
                            ),
                        )
                    })?;
                (history, handles, Storage::Shared { dedicated_error })
            }
        };
        Ok((
            Self {
                id,
                path,
                reader,
                storage,
            },
            stdout,
            stderr,
        ))
    }

    pub(super) fn location(&self) -> String {
        match &self.storage {
            Storage::Dedicated { .. } => format!("Startup log on the SSH host: {:?}.", self.path),
            Storage::Shared { dedicated_error } => format!(
                "Shared startup log on the SSH host: {:?}.\nPer-attempt log unavailable: {}.",
                self.path, dedicated_error.message
            ),
        }
    }

    pub(super) fn record_attempt(&mut self) {
        let location = self.location();
        match &mut self.storage {
            Storage::Dedicated { index, started } => {
                *started = true;
                let appended = index
                    .as_mut()
                    .is_ok_and(|index| writeln!(index, "remote-codex-server: {location}").is_ok());
                if !appended {
                    eprintln!(
                        "remote-codex-server: could not append the attempt location to service.log"
                    );
                }
            }
            Storage::Shared { .. } => {
                eprintln!(
                    "remote-codex-server: using the shared service.log for startup diagnostics"
                );
            }
        }
    }

    pub(super) fn failure(&self) -> io::Result<Fault> {
        startup_fault(&self.reader, self.id)
    }
}

impl Drop for StartupLog {
    fn drop(&mut self) {
        if matches!(&self.storage, Storage::Dedicated { started: false, .. }) {
            // Retirement was deferred. Remove only this unused, newly created log.
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn open_dedicated(root: &Path, attempt: &Path) -> Result<(File, File, File)> {
    paths::private(&root.join("startup-logs"))?;
    let file = OpenOptions::new()
        .read(true)
        .append(true)
        .create_new(true)
        .mode(0o600)
        .open(attempt)
        .map_err(|error| io_fault("dedicated log", error))?;
    clone_handles(file).map_err(|error| {
        let _ = std::fs::remove_file(attempt);
        io_fault("dedicated log", error)
    })
}

fn open_shared(path: &Path) -> Result<File> {
    paths::file(path)?;
    OpenOptions::new()
        .read(true)
        .append(true)
        .open(path)
        .map_err(|error| io_fault("shared log", error))
}

fn clone_handles(file: File) -> io::Result<(File, File, File)> {
    Ok((file.try_clone()?, file.try_clone()?, file))
}

fn io_fault(log: &str, error: io::Error) -> Fault {
    Fault::new("SERVICE_ERROR", &format!("cannot open {log}: {error}"))
}

pub(super) fn startup_log_prefix(startup_id: Uuid) -> String {
    format!("remote-codex-server startup {startup_id}: ")
}

pub(super) fn startup_fault(mut log: &File, startup_id: Uuid) -> io::Result<Fault> {
    // Leave arbitrary output private on the host, including when the old log is shared.
    let end = log.metadata()?.len();
    let start = end.saturating_sub(STARTUP_LOG_BYTES);
    log.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    log.take(end - start).read_to_end(&mut bytes)?;
    let detail = String::from_utf8_lossy(&bytes);
    let prefix = startup_log_prefix(startup_id);
    Ok(detail
        .lines()
        .rev()
        .filter_map(|line| line.strip_prefix(&prefix))
        .find_map(|payload| serde_json::from_str(payload).ok())
        .unwrap_or_else(|| Fault::new("SERVICE_ERROR", "remote service failed to start")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedicated_log_survives_an_unusable_index_and_unused_attempts_are_removed()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        std::fs::create_dir(root.path().join("service.log"))?;
        let (unused, _, _) = StartupLog::open(root.path())?;
        let unused_path = unused.path.clone();
        assert!(unused_path.is_file());
        drop(unused);
        assert!(!unused_path.exists());

        let (mut log, _, mut stderr) = StartupLog::open(root.path())?;
        log.record_attempt();
        assert!(log.location().starts_with("Startup log on the SSH host:"));
        let failure = Fault::new("FIXTURE_FAILURE", "fixture service failed");
        writeln!(
            stderr,
            "{}{}",
            startup_log_prefix(log.id),
            serde_json::json!(failure)
        )?;
        assert_eq!(log.failure()?.code, "FIXTURE_FAILURE");
        assert!(log.path.is_file());
        Ok(())
    }

    #[test]
    fn shared_file_is_explicit_fallback_and_insecure_destinations_are_rejected()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        std::fs::write(root.path().join("startup-logs"), b"fixture obstacle")?;
        let (mut log, _, mut stderr) = StartupLog::open(root.path())?;
        log.record_attempt();
        assert_eq!(log.path, root.path().join("service.log"));
        assert!(log.location().contains("Per-attempt log unavailable:"));
        writeln!(
            stderr,
            "{}{}",
            startup_log_prefix(Uuid::new_v4()),
            serde_json::json!(Fault::new("STALE", "other attempt"))
        )?;
        assert_eq!(log.failure()?.code, "SERVICE_ERROR");
        writeln!(
            stderr,
            "{}{}",
            startup_log_prefix(log.id),
            serde_json::json!(Fault::new("CURRENT", "current attempt"))
        )?;
        assert_eq!(log.failure()?.code, "CURRENT");
        drop((log, stderr));

        let blocked = tempfile::tempdir()?;
        std::fs::write(blocked.path().join("startup-logs"), b"fixture obstacle")?;
        std::fs::create_dir(blocked.path().join("service.log"))?;
        assert!(
            matches!(StartupLog::open(blocked.path()), Err(error) if error.message.starts_with("No private startup log is available."))
        );
        Ok(())
    }
}
