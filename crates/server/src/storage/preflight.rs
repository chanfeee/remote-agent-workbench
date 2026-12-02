use super::{OpenDatabase, begin_database};
use crate::{Checked, Result};
use nix::{
    errno::Errno,
    fcntl::{Flock, FlockArg},
};
use remote_codex_protocol::Fault;
use sqlx::{
    Connection, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteLockingMode},
};
use std::{
    fs,
    io::ErrorKind,
    os::unix::fs::{FileExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::SystemTime,
};

fn sidecar(database: &Path, suffix: &str) -> PathBuf {
    let mut name = database.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}

fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Fault::new(
            "STORAGE_ERROR",
            &format!("cannot inspect {path:?} ({error})"),
        )),
    }
}

pub(crate) fn guard_dotfile_journal(database: &Path) -> Result<()> {
    // With unix-dotfile, SQLite's own shared lock can mask a hot journal.
    let journal = sidecar(database, "-journal");
    let lock_dir = sidecar(database, ".lock");
    if let Some(journal_metadata) = metadata(&journal)?
        && journal_metadata.len() > 0
    {
        let lock_metadata = metadata(&lock_dir)?;
        if !lock_metadata.as_ref().is_some_and(|entry| entry.is_dir()) {
            let lock_state = lock_metadata.as_ref().map_or_else(
                || "is absent".to_owned(),
                |entry| format!("exists but is not a directory ({})", describe_age(entry)),
            );
            return Err(Fault::new(
                "STORAGE_ERROR",
                &format!(
                    "cannot open database with uncommitted rollback journal {journal:?} ({}); SQLite dotlock path {lock_dir:?} {lock_state}. Stop every service process using this database on all nodes, preserve a copy of both files, then perform SQLite rollback recovery on the copies with a compatible SQLite build and verify integrity before restoring them. Do not delete the journal or lock directory while any node may still be using the database.",
                    describe_age(&journal_metadata)
                ),
            ));
        }
    }
    Ok(())
}

pub(super) fn guard_legacy_wal(
    root: &Path,
    database: &Path,
    file: &fs::File,
) -> Result<Option<Flock<fs::File>>> {
    let mut header = [0; 20];
    let wal_header = match file.read_exact_at(&mut header, 0) {
        Ok(()) => header.starts_with(b"SQLite format 3\0") && header[18..20].contains(&2),
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => false,
        Err(error) => return Err(error).checked("STORAGE_ERROR", "cannot read database header"),
    };
    if !wal_header && !metadata(&sidecar(database, "-wal"))?.is_some_and(|entry| entry.len() > 0) {
        return Ok(None);
    }
    let legacy = root.join("service.lock");
    let file = match fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(&legacy)
    {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        result => result.checked("STORAGE_ERROR", "cannot open legacy service lock")?,
    };
    match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
        Ok(lock) => Ok(Some(lock)),
        Err((_, Errno::ENOSYS | Errno::EOPNOTSUPP | Errno::ENOLCK)) => Ok(None),
        Err((_, Errno::EAGAIN)) => Err(Fault::new(
            "SERVICE_UPDATE_BUSY",
            "another node is still running a legacy service on this shared installation; stop it before upgrading",
        )),
        Err((_, error)) => Err(Fault::new(
            "STORAGE_ERROR",
            &format!("cannot inspect legacy service lock ({error})"),
        )),
    }
}

pub(super) fn dotlock_directory(database: &Path, error: &sqlx::Error) -> Option<PathBuf> {
    const SQLITE_BUSY: i32 = 5;
    let code = error.as_database_error()?.code()?.parse::<i32>().ok()?;
    if code & 0xff != SQLITE_BUSY {
        return None;
    }
    let lock_dir = sidecar(database, ".lock");
    fs::symlink_metadata(&lock_dir)
        .ok()?
        .is_dir()
        .then_some(lock_dir)
}

pub(crate) fn dotlock_hint(database: &Path, error: &sqlx::Error) -> Option<String> {
    let lock_dir = dotlock_directory(database, error)?;
    let age = fs::symlink_metadata(&lock_dir)
        .ok()
        .map(|metadata| describe_age(&metadata))
        .unwrap_or_else(|| "modification time unavailable".into());
    Some(format!(
        "; SQLite dotlock directory {lock_dir:?} exists ({age}); identify and stop every database user on every node, then retry. Remove it with rmdir only after confirming all nodes are stopped and the directory is abandoned; never delete it automatically"
    ))
}

fn describe_age(metadata: &fs::Metadata) -> String {
    match metadata.modified() {
        Ok(modified) => match SystemTime::now().duration_since(modified) {
            Ok(age) => format!("modified {modified:?}, {age:?} old"),
            Err(_) => format!("modified {modified:?}, timestamp is in the future"),
        },
        Err(_) => "modification time unavailable".into(),
    }
}

pub(crate) fn sqlite_fault(
    code: &str,
    message: &str,
    error: sqlx::Error,
    hint: Option<&str>,
) -> Fault {
    Fault::new(
        code,
        &format!("{message} ({error}){}", hint.unwrap_or_default()),
    )
}

fn inspection_error(path: &Path, message: &str, error: sqlx::Error) -> Fault {
    let hint = dotlock_hint(path, &error);
    sqlite_fault("STORAGE_ERROR", message, error, hint.as_deref())
}

pub(super) fn database_start_error(path: &Path, error: sqlx::Error) -> Fault {
    inspection_error(path, "cannot initialize remote database", error)
}

pub(super) async fn check(
    path: &Path,
    options: &SqliteConnectOptions,
    dotfile: bool,
) -> Result<()> {
    if dotfile {
        guard_dotfile_journal(path)?;
    }
    let inspect_error = |message, error| inspection_error(path, message, error);
    let mut connection =
        SqliteConnection::connect_with(&options.clone().filename(path).read_only(true))
            .await
            .map_err(|error| inspect_error("cannot inspect database", error))?;
    let result = async {
        let app: i64 = sqlx::query_scalar("PRAGMA application_id")
            .fetch_one(&mut connection)
            .await
            .map_err(|error| inspect_error("cannot read database identity", error))?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&mut connection)
            .await
            .map_err(|error| inspect_error("cannot read database version", error))?;
        let tables: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        )
        .fetch_one(&mut connection)
        .await
        .map_err(|error| inspect_error("cannot inspect schema", error))?;
        if (app == 0x52435356 && matches!(version, 2 | 3))
            || (app == 0 && version == 0 && tables == 0)
        {
            Ok(())
        } else {
            Err(Fault::new(
                "UNSUPPORTED_SCHEMA",
                "database requires another service version or belongs to another application",
            ))
        }
    }
    .await;
    connection
        .close()
        .await
        .map_err(|error| inspect_error("cannot close database inspection", error))?;
    result
}

pub(super) async fn begin_delete(
    options: SqliteConnectOptions,
    path: &Path,
    dotfile: bool,
) -> Result<OpenDatabase> {
    let start_error = |error| database_start_error(path, error);
    if dotfile {
        guard_dotfile_journal(path)?;
    }
    // Switch modes with one exclusive connection so SQLite can read WAL
    // without a shared mapping.
    SqliteConnection::connect_with(
        &options
            .clone()
            .locking_mode(SqliteLockingMode::Exclusive)
            .journal_mode(SqliteJournalMode::Delete),
    )
    .await
    .map_err(start_error)?
    .close()
    .await
    .map_err(start_error)?;
    if dotfile {
        guard_dotfile_journal(path)?;
    }
    begin_database(options, SqliteJournalMode::Delete, 1)
        .await
        .map_err(start_error)?
        .ok_or_else(|| Fault::new("STORAGE_ERROR", "SQLite did not enter DELETE journal mode"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        paths,
        storage::{Store, sqlite_options_for_fs},
    };
    use std::time::Duration;

    #[tokio::test]
    async fn busy_dotfile_preflight_reports_lock_directory() -> Result<()> {
        let fixture = tempfile::tempdir().checked("TEST_ERROR", "cannot create fixture")?;
        let path = fixture.path().join("execution.sqlite3");
        let lock = fixture.path().join("execution.sqlite3.lock");
        paths::file(&path)?;
        fs::create_dir(&lock).checked("TEST_ERROR", "cannot create lock directory")?;
        let options = sqlite_options_for_fs(true).busy_timeout(Duration::ZERO);
        let error = check(&path, &options, true)
            .await
            .err()
            .ok_or_else(|| Fault::new("TEST_ERROR", "preflight should report the busy database"))?;
        assert_eq!(error.code, "STORAGE_ERROR");
        assert!(
            error
                .message
                .contains(&format!("SQLite dotlock directory {lock:?} exists"))
        );
        assert!(error.message.contains("every database user on every node"));
        assert!(error.message.contains("old"));
        assert!(lock.is_dir());
        Ok(())
    }

    #[tokio::test]
    async fn dotfile_startup_preserves_uncommitted_journal() -> Result<()> {
        let root = tempfile::tempdir().checked("TEST_ERROR", "cannot create fixture")?;
        let journal = root.path().join("execution.sqlite3-journal");
        let contents = b"rollback journal";
        fs::write(&journal, contents).checked("TEST_ERROR", "cannot create rollback journal")?;
        let error = Store::open_with_options(
            root.path(),
            sqlite_options_for_fs(true),
            true,
            "fixture-boot".into(),
            "fixture-host".into(),
        )
        .await
        .err()
        .ok_or_else(|| Fault::new("TEST_ERROR", "startup should refuse the journal"))?;
        assert_eq!(error.code, "STORAGE_ERROR");
        assert!(
            error
                .message
                .contains(&format!("uncommitted rollback journal {journal:?}"))
        );
        assert_eq!(
            fs::read(journal).checked("TEST_ERROR", "cannot read rollback journal")?,
            contents
        );
        Ok(())
    }

    #[tokio::test]
    async fn cluster_startup_waits_for_the_legacy_wal_supervisor() -> Result<()> {
        let fixture = tempfile::tempdir().checked("TEST_ERROR", "cannot create fixture")?;
        let root = fixture.path();
        let legacy = Store::open_with_options(
            root,
            sqlite_options_for_fs(false),
            false,
            "old-boot".into(),
            "fixture-host".into(),
        )
        .await?;
        let lock = Flock::lock(
            paths::file(&root.join("service.lock"))?,
            FlockArg::LockSharedNonblock,
        )
        .checked("TEST_ERROR", "cannot lock legacy installation")?;
        legacy.pool.close().await;
        let options = sqlite_options_for_fs(true);
        let error = Store::open_with_options(
            root,
            options.clone(),
            true,
            "new-boot".into(),
            "fixture-host".into(),
        )
        .await
        .err()
        .ok_or_else(|| Fault::new("TEST_ERROR", "startup should wait for the legacy lock"))?;
        assert_eq!(error.code, "SERVICE_UPDATE_BUSY");
        drop(lock);
        let current = Store::open_with_options(
            root,
            options,
            true,
            "new-boot".into(),
            "fixture-host".into(),
        )
        .await?;
        assert_eq!(current.identity, legacy.identity);
        current.pool.close().await;
        Ok(())
    }
}
