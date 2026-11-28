mod execution;
mod jobs;
mod preflight;
mod recovery;
mod retention;

pub(crate) use execution::{Dispatch, Operation};

use crate::{Checked, Result, paths};
use remote_codex_protocol::{Fault, RemoteConfig};
use sqlx::{
    Connection, Sqlite, SqliteConnection, SqlitePool, Transaction,
    sqlite::{
        SqliteConnectOptions, SqliteJournalMode, SqliteLockingMode, SqlitePoolOptions,
        SqliteSynchronous,
    },
};
use std::{path::Path, time::Duration};

#[derive(Clone)]
pub struct Store {
    pub(crate) pool: SqlitePool,
    pub identity: String,
    pub instance: String,
    pub boot_id: String,
}

impl Store {
    pub async fn open(root: &Path) -> Result<Self> {
        Self::open_with_options(root, SqliteConnectOptions::new(), recovery::boot_id()?).await
    }

    async fn open_with_options(
        root: &Path,
        options: SqliteConnectOptions,
        boot_id: String,
    ) -> Result<Self> {
        paths::private(root)?;
        let path = root.join("execution.sqlite3");
        paths::file(&path)?;
        preflight::check(&path).await?;
        let options = options
            .filename(path)
            .synchronous(SqliteSynchronous::Full)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(3));
        let (pool, mut tx) = match begin_database(options.clone(), SqliteJournalMode::Wal).await {
            Ok(Some(database)) => database,
            Ok(None) => begin_delete(options).await?,
            Err(error) if wal_unavailable(&error) => begin_delete(options).await?,
            Err(error) => return Err(database_start_error(error)),
        };
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&mut *tx)
            .await
            .checked("STORAGE_ERROR", "cannot read schema version")?;
        let application: i64 = sqlx::query_scalar("PRAGMA application_id")
            .fetch_one(&mut *tx)
            .await
            .checked("STORAGE_ERROR", "cannot read database identity")?;
        let tables: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        )
        .fetch_one(&mut *tx)
        .await
        .checked("STORAGE_ERROR", "cannot inspect database")?;
        if application == 0 && version == 0 && tables == 0 {
            sqlx::raw_sql(include_str!("storage/schema.sql"))
                .execute(&mut *tx)
                .await
                .checked("STORAGE_ERROR", "cannot initialize remote schema")?;
            sqlx::query("INSERT INTO identity(singleton,id) VALUES(1,?)")
                .bind(uuid::Uuid::new_v4().to_string())
                .execute(&mut *tx)
                .await
                .checked("STORAGE_ERROR", "cannot save remote identity")?;
            sqlx::raw_sql("PRAGMA application_id=1380143958; PRAGMA user_version=3;")
                .execute(&mut *tx)
                .await
                .checked("STORAGE_ERROR", "cannot save schema version")?;
        } else if application == 0x52435356 && version == 2 {
            let profiles: Vec<(String, String)> = sqlx::query_as("SELECT id,config FROM profiles")
                .fetch_all(&mut *tx)
                .await
                .checked("STORAGE_ERROR", "cannot read legacy configurations")?;
            for (id, encoded) in profiles {
                let mut value: serde_json::Value = serde_json::from_str(&encoded)
                    .checked("INVALID_CONFIG", "invalid legacy configuration")?;
                if let Some(object) = value.as_object_mut() {
                    object.remove("codex");
                }
                let config: RemoteConfig = serde_json::from_value(value)
                    .checked("INVALID_CONFIG", "invalid migrated configuration")?;
                // Preserve canonical serialization so an equal revision can be acknowledged.
                let encoded = serde_json::to_string(&config)
                    .checked("INVALID_CONFIG", "cannot encode configuration")?;
                sqlx::query("UPDATE profiles SET config=? WHERE id=?")
                    .bind(encoded)
                    .bind(id)
                    .execute(&mut *tx)
                    .await
                    .checked("STORAGE_ERROR", "cannot migrate configuration")?;
            }
            sqlx::raw_sql("PRAGMA user_version=3;")
                .execute(&mut *tx)
                .await
                .checked("STORAGE_ERROR", "cannot save migrated schema version")?;
        } else if application != 0x52435356 || version != 3 {
            return Err(Fault::new(
                "UNSUPPORTED_SCHEMA",
                "this release requires remote schema 3",
            ));
        }
        let identity = sqlx::query_scalar("SELECT id FROM identity WHERE singleton=1")
            .fetch_one(&mut *tx)
            .await
            .checked("STORAGE_ERROR", "cannot read remote identity")?;
        // A shared database can contain live channels owned by other nodes.
        sqlx::query(
            "UPDATE execution_channels SET state='lost',lost_reason='service_restarted'
             WHERE state='running' AND (boot_id='' OR boot_id=?)",
        )
        .bind(&boot_id)
        .execute(&mut *tx)
        .await
        .checked("STORAGE_ERROR", "cannot reconcile executors")?;
        sqlx::query(
            "UPDATE jobs SET state='unknown' WHERE state IN ('starting','running')
             AND NOT EXISTS (SELECT 1 FROM execution_channels WHERE id=jobs.channel AND state='running')",
        )
        .execute(&mut *tx)
        .await
        .checked("STORAGE_ERROR", "cannot reconcile jobs")?;
        retention::retire_old_jobs(&mut tx).await?;
        tx.commit()
            .await
            .checked("STORAGE_ERROR", "cannot commit remote initialization")?;
        Ok(Self {
            pool,
            identity,
            instance: uuid::Uuid::new_v4().to_string(),
            boot_id,
        })
    }

    pub async fn save_config(&self, profile: &str, config: &RemoteConfig) -> Result<()> {
        let encoded = serde_json::to_string(config)
            .checked("INVALID_CONFIG", "invalid remote configuration")?;
        let changed = sqlx::query("INSERT INTO profiles(id,config,revision) VALUES(?,?,?) ON CONFLICT(id) DO UPDATE SET config=excluded.config,revision=excluded.revision WHERE excluded.revision>profiles.revision OR (excluded.revision=profiles.revision AND excluded.config=profiles.config)")
            .bind(profile).bind(encoded).bind(config.revision).execute(&self.pool).await.checked("STORAGE_ERROR", "cannot persist remote configuration")?;
        if changed.rows_affected() != 1 {
            return Err(Fault::new(
                "REVISION_CONFLICT",
                "configuration revision is stale or conflicts with saved values",
            ));
        }
        Ok(())
    }

    pub async fn config(&self, profile: &str) -> Result<RemoteConfig> {
        let encoded: Option<String> = sqlx::query_scalar("SELECT config FROM profiles WHERE id=?")
            .bind(profile)
            .fetch_optional(&self.pool)
            .await
            .checked("STORAGE_ERROR", "cannot read remote configuration")?;
        serde_json::from_str(&encoded.ok_or_else(|| {
            Fault::new(
                "CONFIG_REQUIRED",
                "server configuration must be synchronized",
            )
        })?)
        .checked("INVALID_CONFIG", "invalid saved remote configuration")
    }

    pub async fn begin_operation(
        &self,
        id: &str,
        digest: &str,
    ) -> Result<Option<serde_json::Value>> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .checked("STORAGE_ERROR", "cannot record operation")?;
        let existing = execution::read_operation(&mut *tx, id).await?;
        if let Some((old, result)) = existing {
            if old != digest {
                return Err(Fault::new(
                    "REQUEST_CONFLICT",
                    "request ID was already used with different arguments",
                ));
            }
            return match result {
                Some(value) => serde_json::from_str(&value)
                    .map(Some)
                    .checked("STORAGE_ERROR", "invalid stored operation result"),
                None => Err(Fault::unknown(
                    "previous operation was dispatched; inspect remote jobs before retrying",
                )),
            };
        }
        execution::insert_operation(&mut tx, id, digest).await?;
        tx.commit()
            .await
            .checked("STORAGE_ERROR", "cannot persist operation intent")?;
        Ok(None)
    }

    pub async fn complete_operation(&self, id: &str, result: &serde_json::Value) -> Result<()> {
        execution::write_operation_result(&self.pool, id, result, None).await
    }
}

type OpenDatabase = (SqlitePool, Transaction<'static, Sqlite>);

async fn begin_database(
    options: SqliteConnectOptions,
    journal: SqliteJournalMode,
) -> sqlx::Result<Option<OpenDatabase>> {
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(options.journal_mode(journal))
        .await?;
    let opened = async {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        // SQLite can decline a journal mode without returning an error.
        let actual: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&mut *tx)
            .await?;
        Ok((actual.parse::<SqliteJournalMode>()? == journal).then_some(tx))
    }
    .await;
    if let Ok(Some(tx)) = opened {
        return Ok(Some((pool, tx)));
    }
    pool.close().await;
    opened.map(|_| None)
}

async fn begin_delete(options: SqliteConnectOptions) -> Result<OpenDatabase> {
    // WAL may already be recorded in the database header. Switch modes with
    // one exclusive connection so SQLite can read WAL without a shared mapping.
    SqliteConnection::connect_with(
        &options
            .clone()
            .locking_mode(SqliteLockingMode::Exclusive)
            .journal_mode(SqliteJournalMode::Delete),
    )
    .await
    .map_err(database_start_error)?
    .close()
    .await
    .map_err(database_start_error)?;
    begin_database(options, SqliteJournalMode::Delete)
        .await
        .map_err(database_start_error)?
        .ok_or_else(|| Fault::new("STORAGE_ERROR", "SQLite did not enter DELETE journal mode"))
}

fn wal_unavailable(error: &sqlx::Error) -> bool {
    const SQLITE_PERM: i32 = 3;
    const SQLITE_READONLY: i32 = 8;
    const SQLITE_IOERR: i32 = 10;
    const SQLITE_CANTOPEN: i32 = 14;
    const SQLITE_PROTOCOL: i32 = 15;
    error
        .as_database_error()
        .and_then(|error| error.code()?.parse::<i32>().ok())
        .is_some_and(|code| {
            matches!(
                code & 0xff,
                SQLITE_PERM | SQLITE_READONLY | SQLITE_IOERR | SQLITE_CANTOPEN | SQLITE_PROTOCOL
            )
        })
}

fn database_start_error(error: sqlx::Error) -> Fault {
    Fault::new(
        "STORAGE_ERROR",
        &format!("cannot initialize remote database ({error})"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn delete_fallback_preserves_identity_and_schema() -> Result<()> {
        let directory = tempfile::tempdir().checked("IO_ERROR", "cannot create test directory")?;
        let root = directory.path().join("state");
        // SQLite's dotfile VFS has no shared-memory methods for WAL.
        let options = SqliteConnectOptions::new().vfs("unix-dotfile");
        let store = Store::open_with_options(&root, options.clone(), "fixture-boot".into()).await?;
        let identity = store.identity.clone();
        store.pool.close().await;

        let reopened = Store::open_with_options(&root, options, "fixture-boot".into()).await?;
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&reopened.pool)
            .await
            .checked("STORAGE_ERROR", "cannot read journal mode")?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&reopened.pool)
            .await
            .checked("STORAGE_ERROR", "cannot read schema version")?;
        assert_eq!(mode, "delete");
        assert_eq!(version, 3);
        assert_eq!(reopened.identity, identity);
        reopened.pool.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn reopening_on_another_node_preserves_live_channels_and_jobs() -> Result<()> {
        let directory = tempfile::tempdir().checked("IO_ERROR", "cannot create test directory")?;
        let root = directory.path().join("state");
        let options = SqliteConnectOptions::new();
        let first = Store::open_with_options(&root, options.clone(), "boot-one".into()).await?;
        first.create_channel("channel", "owner", 1).await?;
        let job = first
            .record_job(
                "owner",
                "channel",
                &serde_json::json!({"processId":"process","cwd":"file:///workspace"}),
                "command",
            )
            .await?;
        first.set_job_state(&job, "running", None).await?;

        let second = Store::open_with_options(&root, options, "boot-two".into()).await?;
        assert_eq!(first.identity, second.identity);
        assert_ne!(first.instance, second.instance);
        let status = second.inspect_execution("owner", "channel").await?;
        assert_eq!(status.state, "lost");
        assert_eq!(status.reason.as_deref(), Some("host_restarted"));
        let active = first.inspect_execution("owner", "channel").await?;
        assert_eq!(active.state, "running");
        assert_eq!(active.reason, None);
        assert_eq!(first.job("owner", &job).await?.state, "running");
        Ok(())
    }
}
