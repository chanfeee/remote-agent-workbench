use super::storage_error;
use crate::Result;
use remote_codex_protocol::Fault;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::path::Path;

pub(super) async fn check(path: &Path, options: &SqliteConnectOptions) -> Result<()> {
    let mut connection =
        SqliteConnection::connect_with(&options.clone().filename(path).read_only(true))
            .await
            .map_err(|error| storage_error("cannot inspect database", error))?;
    let result = async {
        let app: i64 = sqlx::query_scalar("PRAGMA application_id")
            .fetch_one(&mut connection)
            .await
            .map_err(|error| storage_error("cannot read database identity", error))?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&mut connection)
            .await
            .map_err(|error| storage_error("cannot read database version", error))?;
        let tables: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        )
        .fetch_one(&mut connection)
        .await
        .map_err(|error| storage_error("cannot inspect schema", error))?;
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
        .map_err(|error| storage_error("cannot close database inspection", error))?;
    result
}
