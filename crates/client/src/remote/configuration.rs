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
                | ConfigKey::SshKerberos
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
    use crate::{config::ConfigInput, connection::SshEndpoint};

    #[tokio::test]
    async fn kerberos_is_excluded_from_remote_config() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = LocalStore::open(&root.path().join("state")).await?;
        let record = store
            .save_connection(
                &SshEndpoint::parse("fixture.invalid", None)?,
                Some("fixture"),
            )
            .await?;
        assert!(
            !resolve(&store, &record)
                .await?
                .values
                .contains_key("ssh.kerberos")
        );
        let before = store.config_snapshot(&record.id).await?;
        let saved = store
            .set_config(
                &record.id,
                "ssh.kerberos",
                ConfigInput::Plain("delegate"),
                before.revision,
            )
            .await?;
        let config = resolve(&store, &record).await?;
        assert_eq!(config.revision, saved.saved);
        assert!(!config.values.contains_key("ssh.kerberos"));
        assert_eq!(
            config.values.get("background").map(String::as_str),
            Some("true")
        );
        store.close().await;
        Ok(())
    }
}
