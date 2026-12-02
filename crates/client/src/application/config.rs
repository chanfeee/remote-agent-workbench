use super::{Client, ClientNotice, ConfigurationSyncStatus};
use crate::{
    ClientError, Result,
    config::{ConfigInput, ConfigKey, ConfigReport},
    credentials::{NativeVault, set_secret},
    store::ConfigSnapshot,
};
use std::time::Duration;

pub struct ConfigService {
    pub(super) client: Client,
}

impl ConfigService {
    pub async fn list(&self, name: &str, overrides: bool) -> Result<ConfigReport> {
        let state = &self.client.0;
        let server = state.store.find_connection(name).await?;
        state.store.config_report(&server.id, overrides).await
    }

    /// Opening desktop settings can resume a pending revision for a known installation.
    pub async fn list_with_reconciliation(&self, name: &str) -> Result<ConfigReport> {
        let state = &self.client.0;
        let server = state.store.find_connection(name).await?;
        let report = state.store.config_report(&server.id, false).await?;
        let access = state.store.server_access(&server.id).await?;
        if access.remote_identity.is_some()
            && access.service_root.is_some()
            && report.applied_revision != Some(report.saved_revision)
        {
            self.schedule(server, report.saved_revision, false, true)
                .await;
            return self.list(name, false).await;
        }
        Ok(report)
    }

    pub async fn get(&self, name: &str, key: &str) -> Result<ConfigReport> {
        let key = ConfigKey::parse(key)?.name();
        let mut report = self.list(name, false).await?;
        report.items.retain(|item| item.setting.key == key);
        if report.items.is_empty() {
            return Err(ClientError::NotFound);
        }
        Ok(report)
    }

    pub async fn set(
        &self,
        name: &str,
        key: &str,
        value: &str,
        secret: bool,
        expected: Option<i64>,
    ) -> Result<ConfigReport> {
        let state = &self.client.0;
        let server = state.store.find_connection(name).await?;
        let before = state.store.config_snapshot(&server.id).await?;
        let revision = before.revision;
        if expected.is_some_and(|expected| expected != revision.saved) {
            return Err(ClientError::RevisionConflict);
        }
        let result = if secret {
            let vault = NativeVault::new(&state.store.installation_id().await?);
            set_secret(&state.store, &vault, &server.id, key, value, revision).await
        } else {
            state
                .store
                .set_config(&server.id, key, ConfigInput::Plain(value), revision)
                .await
        };
        state.cleanup_credentials().await;
        result?;
        self.synchronize(server, &before, false).await;
        self.list(name, false).await
    }

    /// Validate all plain settings before committing one optimistic transaction.
    pub async fn set_many(
        &self,
        name: &str,
        updates: &[(String, String)],
        expected: i64,
    ) -> Result<ConfigReport> {
        self.save_many(name, updates, expected, false).await
    }

    /// Return local settings promptly if a desktop client is still applying them remotely.
    pub async fn set_many_deferred(
        &self,
        name: &str,
        updates: &[(String, String)],
        expected: i64,
    ) -> Result<ConfigReport> {
        self.save_many(name, updates, expected, true).await
    }

    async fn save_many(
        &self,
        name: &str,
        updates: &[(String, String)],
        expected: i64,
        deferred: bool,
    ) -> Result<ConfigReport> {
        let state = &self.client.0;
        let server = state.store.find_connection(name).await?;
        let before = state.store.config_snapshot(&server.id).await?;
        let revision = before.revision;
        if revision.saved != expected {
            return Err(ClientError::RevisionConflict);
        }
        state
            .store
            .set_many_config(&server.id, updates, revision)
            .await?;
        self.synchronize(server, &before, deferred).await;
        self.list(name, false).await
    }

    pub async fn unset(
        &self,
        name: &str,
        key: &str,
        expected: Option<i64>,
    ) -> Result<ConfigReport> {
        let state = &self.client.0;
        let server = state.store.find_connection(name).await?;
        let before = state.store.config_snapshot(&server.id).await?;
        let revision = before.revision;
        if expected.is_some_and(|expected| expected != revision.saved) {
            return Err(ClientError::RevisionConflict);
        }
        let result = state.store.unset_config(&server.id, key, revision).await;
        state.cleanup_credentials().await;
        result?;
        self.synchronize(server, &before, false).await;
        self.list(name, false).await
    }

    async fn synchronize(
        &self,
        server: crate::store::ConnectionRecord,
        before: &ConfigSnapshot,
        deferred: bool,
    ) {
        let state = &self.client.0;
        let Ok(after) = state.store.config_snapshot(&server.id).await else {
            return;
        };
        let changed = before
            .effective
            .entries()
            .chain(after.effective.entries())
            .any(|(key, _)| {
                !matches!(
                    key,
                    ConfigKey::ReconnectMaxAttempts
                        | ConfigKey::SessionSyncEnabled
                        | ConfigKey::SessionSyncDir
                        | ConfigKey::WindowsSshTransport
                ) && before.effective.get(key) != after.effective.get(key)
            });
        let retry_pending = !changed
            && before.revision == after.revision
            && state
                .store
                .server_access(&server.id)
                .await
                .is_ok_and(|access| {
                    access.remote_identity.is_some()
                        && access.applied_revision != Some(after.revision.saved)
                });
        if !changed && !retry_pending {
            return;
        }
        self.schedule(server, after.revision.saved, true, deferred)
            .await;
    }

    async fn schedule(
        &self,
        server: crate::store::ConnectionRecord,
        revision: i64,
        explicit: bool,
        deferred: bool,
    ) {
        let state = &self.client.0;
        let notify = state.options.notice.clone().map(|notice| {
            let name = server.name.clone();
            let id = server.id.clone();
            move |revision, status| {
                notice(ClientNotice::ConfigurationSync {
                    server_id: id.clone(),
                    server: name.clone(),
                    revision,
                    status,
                });
            }
        });
        let Ok(Some(waiter)) = state.connections.synchronize_after_config_change(
            &state.store,
            server,
            revision,
            explicit,
            state.options.ssh_config.clone(),
            !state.options.disable_saved_ssh_passwords,
        ) else {
            return;
        };
        let wait = if deferred {
            Duration::from_millis(250)
        } else {
            Duration::from_secs(40)
        };
        match tokio::time::timeout(wait, waiter.clone().settled()).await {
            Ok(Some(outcome)) if deferred || outcome.result.is_err() => {
                if let Some(notify) = notify
                    && waiter.claim_notice()
                {
                    notify(outcome.revision, sync_status(&outcome.result));
                }
            }
            Err(_) => {
                if let Some(notify) = notify {
                    notify(revision, ConfigurationSyncStatus::Pending);
                    if deferred && waiter.claim_notice() {
                        tokio::spawn(async move {
                            if let Some(outcome) = waiter.settled().await {
                                notify(outcome.revision, sync_status(&outcome.result));
                            }
                        });
                    }
                }
            }
            Ok(_) => {}
        }
    }
}

fn sync_status(
    result: &std::result::Result<(), std::sync::Arc<ClientError>>,
) -> ConfigurationSyncStatus {
    match result {
        Ok(()) => ConfigurationSyncStatus::Applied,
        Err(error) if error.code() == "REVISION_CONFLICT" => ConfigurationSyncStatus::Conflict,
        Err(error) if error.outcome_is_unknown() => ConfigurationSyncStatus::Unconfirmed,
        Err(_) => ConfigurationSyncStatus::Failed,
    }
}
