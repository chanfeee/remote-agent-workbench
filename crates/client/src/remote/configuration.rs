use super::Remote;
use crate::{
    ClientError, Result,
    config::{ConfigKey, ConfigValue},
    credentials::{CredentialVault, NativeVault},
    store::{ConfigSnapshot, LocalStore},
};
use remote_codex_protocol::{RemoteConfig, Request};
use std::{collections::BTreeMap, time::Duration};
use tokio::time::timeout;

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

pub(super) async fn synchronize(
    remote: &Remote,
    store: &LocalStore,
    check: impl Fn(&ConfigSnapshot) -> Result<()>,
) -> Result<ConfigSnapshot> {
    timeout(SYNC_BUDGET, reconcile(remote, store, &check))
        .await
        .map_err(|_| ClientError::Timeout)?
        .map_err(|failure| failure.error)
}

pub(super) async fn reconcile(
    remote: &Remote,
    store: &LocalStore,
    check: &impl Fn(&ConfigSnapshot) -> Result<()>,
) -> std::result::Result<ConfigSnapshot, ConfigureFailure> {
    let mut delay = Duration::from_millis(250);
    loop {
        match timeout(SYNC_BUDGET, sync_once(remote, store, check))
            .await
            .map_err(|_| ClientError::Timeout)?
        {
            Ok(Some(snapshot)) => return Ok(snapshot),
            Ok(None) => continue, // A concurrent save superseded this attempt.
            Err(failure) if storage_busy(&failure.error) => {}
            Err(failure) => return Err(failure),
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(5));
    }
}

async fn sync_once(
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
    let access = store.server_access(&server.id).await?;
    if access.service_root.as_deref() != Some(root)
        || store.connection_by_id(&server.id).await?.endpoint != server.endpoint
    {
        return Err(ClientError::RevisionConflict.into());
    }
    if access
        .remote_identity
        .is_some_and(|id| id != remote.identity.identity)
    {
        return Err(ClientError::from(remote_codex_protocol::Fault::new(
            "REMOTE_IDENTITY_CHANGED",
            "remote installation identity changed before synchronization",
        ))
        .into());
    }
    let snapshot = store.config_snapshot(&server.id).await?;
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
