use crate::Result;
use remote_codex_protocol::Fault;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) fn dotlock_hint(database: &Path, error: &sqlx::Error) -> Option<String> {
    const SQLITE_BUSY: i32 = 5;
    let code = error.as_database_error()?.code()?.parse::<i32>().ok()?;
    if code & 0xff != SQLITE_BUSY {
        return None;
    }
    let mut lock_dir = database.as_os_str().to_os_string();
    lock_dir.push(".lock");
    let lock_dir = PathBuf::from(lock_dir);
    fs::symlink_metadata(&lock_dir).ok()?.is_dir().then(|| {
        format!("; lock directory {lock_dir:?} exists; use rmdir only after confirming no process is using the database on any node")
    })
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

pub(super) async fn check(path: &Path, options: &SqliteConnectOptions) -> Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Checked, paths, storage::sqlite_options_for_fs};
    use std::time::Duration;

    #[tokio::test]
    async fn busy_dotfile_preflight_reports_lock_directory() -> Result<()> {
        let fixture = tempfile::tempdir().checked("TEST_ERROR", "cannot create fixture")?;
        let path = fixture.path().join("execution.sqlite3");
        let lock = fixture.path().join("execution.sqlite3.lock");
        paths::file(&path)?;
        fs::create_dir(&lock).checked("TEST_ERROR", "cannot create lock directory")?;
        let options = sqlite_options_for_fs(true).busy_timeout(Duration::ZERO);
        let error = check(&path, &options)
            .await
            .err()
            .ok_or_else(|| Fault::new("TEST_ERROR", "preflight should report the busy database"))?;
        assert_eq!(error.code, "STORAGE_ERROR");
        assert!(
            error
                .message
                .contains(&format!("lock directory {lock:?} exists"))
        );
        assert!(
            error
                .message
                .contains("no process is using the database on any node")
        );
        assert!(lock.is_dir());
        Ok(())
    }
}
