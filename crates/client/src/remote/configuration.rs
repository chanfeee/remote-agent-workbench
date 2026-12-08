use super::Remote;
use crate::{
    ClientError, Result,
    config::{ConfigKey, ConfigValue},
    credentials::{CredentialVault, NativeVault},
    store::{ConfigSnapshot, LocalStore},
};
use remote_codex_protocol::{RemoteConfig, Request};
use std::{collections::BTreeMap, future::Future, time::Duration};
use tokio::time::{Instant, sleep_until, timeout_at};

const SYNC_BUDGET: Duration = Duration::from_secs(40);

pub(crate) struct ConfigureFailure {
    pub(crate) revision: Option<i64>,
    pub(crate) error: ClientError,
}

impl From<ClientError> for ConfigureFailure {
    fn from(error: ClientError) -> Self {
        Self {
            revision: None,
            error,
        }
    }
}

pub(super) async fn synchronize<F>(sync_once: impl FnMut() -> F) -> Result<ConfigSnapshot>
where
    F: Future<Output = std::result::Result<Option<ConfigSnapshot>, ConfigureFailure>>,
{
    reconcile(sync_once).await.map_err(|failure| failure.error)
}

pub(super) async fn reconcile<F>(
    mut sync_once: impl FnMut() -> F,
) -> std::result::Result<ConfigSnapshot, ConfigureFailure>
where
    F: Future<Output = std::result::Result<Option<ConfigSnapshot>, ConfigureFailure>>,
{
    let deadline = Instant::now() + SYNC_BUDGET;
    let mut last_busy = None;
    let mut delay = Duration::from_millis(250);
    while Instant::now() < deadline {
        let Ok(result) = timeout_at(deadline, sync_once()).await else {
            break;
        };
        match result {
            Ok(Some(snapshot)) => return Ok(snapshot),
            Ok(None) => continue, // A concurrent save superseded this attempt.
            Err(failure) if storage_busy(&failure.error) => last_busy = Some(failure),
            Err(failure) => return Err(failure),
        }
        sleep_until((Instant::now() + delay).min(deadline)).await;
        delay = (delay * 2).min(Duration::from_secs(5));
    }
    Err(last_busy.unwrap_or_else(|| ClientError::Timeout.into()))
}

pub(super) async fn sync_once(
    remote: &Remote,
    store: &LocalStore,
    check: &impl Fn(&ConfigSnapshot) -> Result<()>,
) -> std::result::Result<Option<ConfigSnapshot>, ConfigureFailure> {
    let server = &remote.server;
    let root = remote
        .access
        .service_root
        .as_deref()
        .ok_or(ClientError::RemoteResponse)?;
    let snapshot = store
        .config_for_remote(server, &remote.identity.identity, root)
        .await?;
    let revision = snapshot.revision.saved;
    let attempt = async {
        check(&snapshot)?;
        configure(remote, store, snapshot, root).await
    };
    attempt.await.map_err(|error| ConfigureFailure {
        revision: Some(revision),
        error,
    })
}

async fn configure(
    remote: &Remote,
    store: &LocalStore,
    snapshot: ConfigSnapshot,
    root: &str,
) -> Result<Option<ConfigSnapshot>> {
    let server = &remote.server;
    let revision = snapshot.revision.saved;
    let config = resolve(store, &snapshot).await?;
    let response = remote.call(Request::Configure(config)).await;
    let response = match response {
        Err(error) if error.code() == "REVISION_CONFLICT" => {
            // Only supersession by an observed newer local save warrants another attempt.
            if store.config_snapshot(&server.id).await?.revision.saved > revision {
                return Ok(None);
            }
            return Err(error);
        }
        result => result?,
    };
    if response.get("revision").and_then(serde_json::Value::as_i64) != Some(revision) {
        return Err(ClientError::RemoteResponse);
    }
    store
        .acknowledge_config(server, revision, &remote.identity.identity, root)
        .await?;
    let current = store.config_snapshot(&server.id).await?;
    Ok((current.revision.saved == revision).then_some(snapshot))
}

pub(crate) fn storage_busy(error: &ClientError) -> bool {
    let ClientError::RemoteFault(code, message, false) = error else {
        return false;
    };
    // Compatible protocol-4 services emitted these exact configuration-write faults
    // before configuration contention had its own fault code.
    code == "CONFIG_STORAGE_BUSY"
        || (code == "STORAGE_ERROR"
            && message.starts_with("cannot persist remote configuration (")
            && (message.contains("(code: 5) database is locked")
                || message.contains("(code: 6) database table is locked")))
}

async fn resolve(store: &LocalStore, snapshot: &ConfigSnapshot) -> Result<RemoteConfig> {
    let vault = NativeVault::new(&store.installation_id().await?);
    let mut values = BTreeMap::new();
    for (key, value) in snapshot.effective.entries() {
        if matches!(
            key,
            ConfigKey::ReconnectMaxAttempts
                | ConfigKey::SyncSkills
                | ConfigKey::ServiceDataDir
                | ConfigKey::SessionSyncEnabled
                | ConfigKey::SessionSyncDir
                | ConfigKey::WindowsSshTransport
        ) || (*key == ConfigKey::RemoteCodexPath
            && snapshot.effective.remote_codex_path().is_none())
        {
            continue;
        }
        // Version 4 services predating HPC settings reject unknown configuration keys.
        if matches!(key, ConfigKey::EnvPreset | ConfigKey::EnvPassthrough)
            && key.spec().default.as_ref() == Some(value)
        {
            continue;
        }
        let raw = match value {
            ConfigValue::Secret(reference) => vault.read(reference).await?.to_string(),
            ConfigValue::Text(value) => value.clone(),
            value => serde_json::to_string(&value.visible())?
                .trim_matches('"')
                .to_owned(),
        };
        values.insert(key.name(), raw);
    }
    Ok(RemoteConfig {
        values,
        revision: snapshot.revision.saved,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUSY_MESSAGE: &str =
        "Database \"execution.sqlite3\". Lock directory \"execution.sqlite3.lock\" was observed.";
    const TEST_LIMIT: Duration = Duration::from_secs(41);

    fn busy(revision: i64) -> ConfigureFailure {
        ConfigureFailure {
            revision: Some(revision),
            error: ClientError::RemoteFault(
                "CONFIG_STORAGE_BUSY".into(),
                BUSY_MESSAGE.into(),
                false,
            ),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn synchronize_preserves_busy_when_the_next_attempt_times_out() {
        let started = Instant::now();
        let mut attempts = 0;
        let result = tokio::time::timeout(
            TEST_LIMIT,
            synchronize(|| {
                attempts += 1;
                let first = attempts == 1;
                async move {
                    if first {
                        Err(busy(1))
                    } else {
                        std::future::pending().await
                    }
                }
            }),
        )
        .await;
        assert!(
            matches!(result, Ok(Err(ClientError::RemoteFault(code, message, false)))
            if code == "CONFIG_STORAGE_BUSY" && message == BUSY_MESSAGE)
        );
        assert_eq!(attempts, 2);
        assert_eq!(started.elapsed(), SYNC_BUDGET);
    }

    #[tokio::test(start_paused = true)]
    async fn reconcile_preserves_the_latest_busy_revision_within_one_budget() {
        let started = Instant::now();
        let mut attempts = 0;
        let result = tokio::time::timeout(
            TEST_LIMIT,
            reconcile(|| {
                attempts += 1;
                std::future::ready(Err(busy(attempts)))
            }),
        )
        .await;
        assert!(matches!(result, Ok(Err(ConfigureFailure {
            revision: Some(revision), error: ClientError::RemoteFault(code, message, false),
        })) if revision == attempts && code == "CONFIG_STORAGE_BUSY" && message == BUSY_MESSAGE));
        assert!(attempts > 1);
        assert_eq!(started.elapsed(), SYNC_BUDGET);
    }

    #[tokio::test(start_paused = true)]
    async fn synchronize_reports_a_timeout_without_observed_contention() {
        let started = Instant::now();
        let result = tokio::time::timeout(TEST_LIMIT, synchronize(std::future::pending)).await;
        assert!(matches!(result, Ok(Err(ClientError::Timeout))));
        assert_eq!(started.elapsed(), SYNC_BUDGET);
    }

    #[test]
    fn configuration_retries_only_definite_configuration_contention() {
        let fault = |code: &str, message: &str, unknown| {
            ClientError::RemoteFault(code.into(), message.into(), unknown)
        };
        let old_busy = "cannot persist remote configuration (error returned from database: (code: 5) database is locked)";
        assert!(storage_busy(&fault("CONFIG_STORAGE_BUSY", "busy", false)));
        assert!(storage_busy(&fault("STORAGE_ERROR", old_busy, false)));
        assert!(!storage_busy(&fault("STORAGE_ERROR", old_busy, true)));
        assert!(!storage_busy(&fault(
            "STORAGE_ERROR",
            "cannot inspect execution (error returned from database: (code: 5) database is locked)",
            false
        )));
        assert!(!storage_busy(&fault(
            "REVISION_CONFLICT",
            "configuration changed",
            false
        )));
        assert!(!storage_busy(&ClientError::Timeout));
    }
}
