use crate::{
    Result,
    config::{ConfigKey, ConfigValue},
    credentials::{CredentialVault, NativeVault},
    store::{ConnectionRecord, LocalStore},
};
use remote_codex_protocol::RemoteConfig;
use std::collections::BTreeMap;

pub(super) async fn resolve(store: &LocalStore, record: &ConnectionRecord) -> Result<RemoteConfig> {
    let snapshot = store.config_snapshot(&record.id).await?;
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
