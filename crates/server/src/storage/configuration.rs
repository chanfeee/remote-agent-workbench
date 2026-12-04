use super::{Store, preflight, storage_error};
use crate::{Checked, Result};
use remote_codex_protocol::{Fault, RemoteConfig};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

impl Store {
    pub async fn save_config(&self, profile: &str, config: &RemoteConfig) -> Result<()> {
        let started = Instant::now();
        let encoded = serde_json::to_string(config)
            .checked("INVALID_CONFIG", "invalid remote configuration")?;
        let saved = self
            .persist_config(profile, config.revision, &encoded)
            .await;
        let elapsed = started.elapsed();
        let log = saved.is_err() || elapsed >= Duration::from_secs(5);
        let options = self.pool.connect_options();
        let database = options.get_filename();
        let dotlock = if log && self.dotfile_locking {
            preflight::dotlock_directory(database)
        } else {
            None
        };
        let result = match saved {
            Ok(true) => Ok(()),
            Ok(false) => Err(Fault::new(
                "REVISION_CONFLICT",
                "configuration revision is stale or conflicts with saved values",
            )),
            Err(error) => Err(config_save_error(error, database, dotlock.as_ref())),
        };
        if log {
            let code = result.as_ref().err().map_or("none", |fault| &fault.code);
            let dotlock = if dotlock.is_some() {
                "observed"
            } else if self.dotfile_locking {
                "not_observed"
            } else {
                "not_applicable"
            };
            eprintln!(
                "save_config elapsed_ms={} code={code} dotfile_locking={} dotlock={dotlock}",
                elapsed.as_millis(),
                self.dotfile_locking,
            );
        }
        result
    }

    async fn persist_config(
        &self,
        profile: &str,
        revision: i64,
        encoded: &str,
    ) -> std::result::Result<bool, sqlx::Error> {
        // Even a read acquires the exclusive lock under unix-dotfile.
        if !self.dotfile_locking
            && let Some(matches) = sqlx::query_scalar(
                "SELECT revision=?2 AND config=?3 FROM profiles WHERE id=?1 AND revision>=?2",
            )
            .bind(profile)
            .bind(revision)
            .bind(encoded)
            .fetch_optional(&self.pool)
            .await?
        {
            return Ok(matches);
        }
        // The write rechecks the revision and contents if another writer commits first.
        let changed = sqlx::query(
            "INSERT INTO profiles(id,config,revision) VALUES(?,?,?)
             ON CONFLICT(id) DO UPDATE SET config=excluded.config,revision=excluded.revision
             WHERE excluded.revision>profiles.revision
                OR (excluded.revision=profiles.revision AND excluded.config=profiles.config)",
        )
        .bind(profile)
        .bind(encoded)
        .bind(revision)
        .execute(&self.pool)
        .await?;
        Ok(changed.rows_affected() == 1)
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
}

fn config_save_error(
    error: sqlx::Error,
    database: &Path,
    dotlock: Option<&(PathBuf, fs::Metadata)>,
) -> Fault {
    const SQLITE_BUSY: i32 = 5;
    const SQLITE_LOCKED: i32 = 6;
    let locked = error
        .as_database_error()
        .and_then(|error| error.code()?.parse::<i32>().ok())
        .is_some_and(|code| matches!(code & 0xff, SQLITE_BUSY | SQLITE_LOCKED));
    let message = "cannot persist remote configuration";
    if !locked {
        return storage_error(message, error);
    }

    let mut hint = format!(". Database {database:?}. Retry after the database lock is released.");
    if let Some((directory, metadata)) = dotlock {
        let age = preflight::describe_age(metadata);
        hint.push_str(&format!(
            " Lock directory {directory:?} was observed ({age}). Its presence alone cannot distinguish an active lock from a leftover lock."
        ));
    }
    preflight::sqlite_fault("CONFIG_STORAGE_BUSY", message, error, Some(&hint))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::sqlite_options_for_fs;
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteLockingMode};

    #[tokio::test]
    async fn update_reports_held_lock_and_persists_after_it_is_released()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        for cluster in [false, true] {
            let root = tempfile::tempdir()?;
            let database = root.path().join("execution.sqlite3");
            let options = sqlite_options_for_fs(cluster).busy_timeout(Duration::from_millis(40));
            let store = Store::open_with_options(
                root.path(),
                options.clone(),
                cluster,
                "fixture-boot".into(),
                "fixture-host".into(),
            )
            .await?;
            let previous = RemoteConfig {
                revision: 1,
                values: [("background".into(), "true".into())].into(),
            };
            store.save_config("profile", &previous).await?;
            let next = RemoteConfig {
                revision: 2,
                values: [
                    ("background".into(), "false".into()),
                    ("env.TEST_TOKEN".into(), "fixture-secret-value".into()),
                ]
                .into(),
            };
            let directory = root.path().join("execution.sqlite3.lock");
            if !cluster {
                std::fs::create_dir(&directory)?;
            }
            let mut writer = SqliteConnection::connect_with(
                &options
                    .filename(&database)
                    .locking_mode(SqliteLockingMode::Normal),
            )
            .await?;
            let lock = writer.begin_with("BEGIN IMMEDIATE").await?;
            let error = store
                .save_config("profile", &next)
                .await
                .err()
                .ok_or("configuration unexpectedly saved while a competing lock was held")?;
            assert_eq!(error.code, "CONFIG_STORAGE_BUSY");
            assert!(!error.outcome_unknown);
            assert!(error.message.contains("(code: 5) database is locked"));
            assert!(error.message.contains(&format!("Database {database:?}")));
            assert!(
                error
                    .message
                    .contains("Retry after the database lock is released")
            );
            assert!(!error.message.contains("background"));
            assert!(!error.message.contains("fixture-secret-value"));
            if cluster {
                assert!(directory.is_dir());
                assert!(
                    error
                        .message
                        .contains(&format!("Lock directory {directory:?} was observed"))
                );
                assert!(
                    error
                        .message
                        .contains("cannot distinguish an active lock from a leftover lock")
                );
                assert!(error.message.contains(" old"), "{}", error.message);
                assert!(!error.message.contains("rmdir"));
            } else {
                assert!(!error.message.contains("Lock directory"));
            }

            lock.rollback().await?;
            assert!(store.config("profile").await? == previous);
            store.save_config("profile", &next).await?;
            assert!(store.config("profile").await? == next);
            store.save_config("profile", &next).await?;
            for conflicting in [
                previous.clone(),
                RemoteConfig {
                    revision: next.revision,
                    values: previous.values,
                },
            ] {
                let result = store.save_config("profile", &conflicting).await;
                assert!(matches!(result, Err(error) if error.code == "REVISION_CONFLICT"));
            }
            assert!(store.config("profile").await? == next);
        }
        Ok(())
    }
}
