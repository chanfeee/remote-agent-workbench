mod execution;
mod jobs;
pub(crate) mod preflight;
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

const DOTFILE_VFS: &str = "unix-dotfile";

pub(crate) fn sqlite_options(root: &Path) -> (SqliteConnectOptions, bool) {
    let is_cluster_fs = std::env::var_os("REMOTE_CODEX_SQLITE_VFS")
        .is_some_and(|vfs| vfs == DOTFILE_VFS)
        || cluster_filesystem(root);
    (sqlite_options_for_fs(is_cluster_fs), is_cluster_fs)
}

pub(crate) fn sqlite_options_for_fs(is_cluster_fs: bool) -> SqliteConnectOptions {
    let options = SqliteConnectOptions::new().busy_timeout(Duration::from_secs(10));
    if is_cluster_fs {
        // One-off connections can inspect old WAL databases without shared memory.
        options
            .vfs(DOTFILE_VFS)
            .locking_mode(SqliteLockingMode::Exclusive)
    } else {
        options
    }
}

#[cfg(target_os = "linux")]
fn cluster_filesystem(root: &Path) -> bool {
    nix::sys::statfs::statfs(root).is_ok_and(|stats| {
        matches!(
            stats.filesystem_type().0 as u32,
            0x5346_414f | 0x6b41_4653 // OpenAFS and AFS
                | 0x0bd0_0bd0 | 0x6969 | 0x6573_5546 // Lustre, NFS, FUSE
                | 0x517b | 0xfe53_4d42 | 0xff53_4d42 // SMB, SMB2, CIFS
                | 0x00c3_6400 | 0x4750_4653 | 0x0102_1997 // Ceph, GPFS, 9P
                | 0x1983_0326 | 0xaaad_7678 // BeeGFS, PanFS
                | 0x7461_636f | 0x0116_1970 // OCFS2, GFS2
                | 0x2003_0528 | 0x7375_7245 // PVFS2/OrangeFS, Coda
        )
    })
}

#[cfg(not(target_os = "linux"))]
fn cluster_filesystem(_root: &Path) -> bool {
    false
}

#[derive(Clone)]
pub struct Store {
    pub(crate) pool: SqlitePool,
    pub identity: String,
    pub instance: String,
    pub boot_id: String,
}

impl Store {
    pub async fn open(root: &Path) -> Result<Self> {
        paths::private(root)?;
        let (options, is_cluster_fs) = sqlite_options(root);
        Self::open_with_options(root, options, is_cluster_fs, recovery::boot_id()?).await
    }

    async fn open_with_options(
        root: &Path,
        options: SqliteConnectOptions,
        is_cluster_fs: bool,
        boot_id: String,
    ) -> Result<Self> {
        let path = root.join("execution.sqlite3");
        paths::file(&path)?;
        preflight::check(&path, &options).await?;
        let options = options
            .filename(&path)
            .synchronous(SqliteSynchronous::Full)
            .foreign_keys(true);
        let (pool, mut tx) = if is_cluster_fs {
            begin_delete(options, &path).await?
        } else {
            match begin_database(options.clone(), SqliteJournalMode::Wal, 4).await {
                Ok(Some(database)) => database,
                Ok(None) => begin_delete(options, &path).await?,
                Err(error) if wal_unavailable(&error) => {
                    begin_delete(options.vfs(DOTFILE_VFS), &path).await?
                }
                Err(error) => return Err(preflight::database_start_error(&path, error)),
            }
        };
        let initialized = async {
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
            Ok(identity)
        }
        .await;
        let identity = match initialized {
            Ok(identity) => identity,
            Err(error) => {
                // Wait for the SQLite worker to roll back and release the lock before exit.
                pool.close().await;
                return Err(error);
            }
        };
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
            .bind(profile).bind(encoded).bind(config.revision).execute(&self.pool).await
            .map_err(|error| storage_error("cannot persist remote configuration", error))?;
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
            .map_err(|error| storage_error("cannot read remote configuration", error))?;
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
            .map_err(|error| storage_error("cannot record operation", error))?;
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
            .map_err(|error| storage_error("cannot persist operation intent", error))?;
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
    max_connections: u32,
) -> sqlx::Result<Option<OpenDatabase>> {
    let pool = SqlitePoolOptions::new()
        .max_connections(max_connections)
        .connect_with(
            options
                .locking_mode(SqliteLockingMode::Normal)
                .journal_mode(journal),
        )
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

async fn begin_delete(options: SqliteConnectOptions, path: &Path) -> Result<OpenDatabase> {
    let start_error = |error| preflight::database_start_error(path, error);
    // WAL may already be recorded in the database header. Switch modes with
    // one exclusive connection so SQLite can read WAL without a shared mapping.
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
    begin_database(options, SqliteJournalMode::Delete, 1)
        .await
        .map_err(start_error)?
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

fn storage_error(message: &str, error: sqlx::Error) -> Fault {
    preflight::sqlite_fault("STORAGE_ERROR", message, error, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database_start_error(error: sqlx::Error) -> Fault {
        storage_error("cannot initialize remote database", error)
    }

    #[tokio::test]
    async fn delete_fallback_preserves_identity_and_schema() -> Result<()> {
        let directory = tempfile::tempdir().checked("IO_ERROR", "cannot create test directory")?;
        let root = directory.path();
        // SQLite's dotfile VFS has no shared-memory methods for WAL.
        let options = sqlite_options_for_fs(false).vfs(DOTFILE_VFS);
        let store =
            Store::open_with_options(root, options.clone(), false, "fixture-boot".into()).await?;
        let identity = store.identity.clone();
        store.pool.close().await;

        let reopened =
            Store::open_with_options(root, options, false, "fixture-boot".into()).await?;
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
    async fn failed_initialization_releases_dotfile_lock() -> Result<()> {
        let directory = tempfile::tempdir().checked("IO_ERROR", "cannot create test directory")?;
        let root = directory.path();
        let database = root.join("execution.sqlite3");
        paths::file(&database)?;
        let options = sqlite_options_for_fs(true);
        let mut connection = SqliteConnection::connect_with(&options.clone().filename(database))
            .await
            .map_err(database_start_error)?;
        // Preflight accepts schema 3, but initialization fails inside BEGIN IMMEDIATE.
        sqlx::raw_sql("PRAGMA application_id=1380143958; PRAGMA user_version=3;")
            .execute(&mut connection)
            .await
            .map_err(database_start_error)?;
        connection.close().await.map_err(database_start_error)?;

        let opened = Store::open_with_options(root, options, true, "fixture-boot".into()).await;
        let error = opened
            .err()
            .ok_or_else(|| Fault::new("TEST_ERROR", "missing identity table should fail open"))?;
        assert_eq!(error.code, "STORAGE_ERROR");
        assert_eq!(error.message, "cannot read remote identity");
        assert!(!root.join("execution.sqlite3.lock").exists());
        Ok(())
    }

    #[tokio::test]
    async fn cluster_nodes_share_profiles_in_delete_mode() -> Result<()> {
        let directory = tempfile::tempdir().checked("IO_ERROR", "cannot create test directory")?;
        let root = directory.path();
        let config = RemoteConfig {
            revision: 1,
            values: [("background".into(), "true".into())].into(),
        };
        let legacy =
            Store::open_with_options(root, sqlite_options_for_fs(false), false, "boot-one".into())
                .await?;
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&legacy.pool)
            .await
            .map_err(database_start_error)?;
        assert_eq!(mode, "wal");
        legacy.save_config("profile", &config).await?;
        legacy.pool.close().await;

        let options = sqlite_options_for_fs(true);
        let first =
            Store::open_with_options(root, options.clone(), true, "boot-one".into()).await?;
        let second = Store::open_with_options(root, options, true, "boot-two".into()).await?;
        assert_eq!(first.identity, legacy.identity);
        assert_eq!(second.identity, first.identity);
        for store in [&first, &second] {
            assert_eq!(store.pool.options().get_max_connections(), 1);
            let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
                .fetch_one(&store.pool)
                .await
                .map_err(database_start_error)?;
            assert_eq!(mode, "delete");
            let timeout: i64 = sqlx::query_scalar("PRAGMA busy_timeout")
                .fetch_one(&store.pool)
                .await
                .map_err(database_start_error)?;
            assert_eq!(timeout, 10_000);
            assert!(store.config("profile").await? == config);
        }

        let tx = first
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(database_start_error)?;
        assert!(root.join("execution.sqlite3.lock").is_dir());
        tx.rollback().await.map_err(database_start_error)?;
        tokio::try_join!(
            first.save_config("first", &config),
            second.save_config("second", &config),
        )?;
        let (first_read, second_read) =
            tokio::try_join!(first.config("second"), second.config("first"))?;
        assert!(first_read == config && second_read == config);
        Ok(())
    }

    #[tokio::test]
    async fn reopening_on_another_node_preserves_live_channels_and_jobs() -> Result<()> {
        let directory = tempfile::tempdir().checked("IO_ERROR", "cannot create test directory")?;
        let root = directory.path();
        let options = sqlite_options_for_fs(false);
        let first =
            Store::open_with_options(root, options.clone(), false, "boot-one".into()).await?;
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

        let second = Store::open_with_options(root, options, false, "boot-two".into()).await?;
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
