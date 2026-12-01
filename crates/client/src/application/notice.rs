use super::State;
use crate::credentials::{self, NativeVault};
use std::sync::{Arc, atomic::Ordering};

/// Notices contain no credential values, references or raw vault diagnostics.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "code")]
pub enum ClientNotice {
    #[serde(rename = "CREDENTIAL_CLEANUP_PENDING")]
    CredentialCleanupPending,
    #[serde(rename = "CONFIGURATION_SYNC")]
    ConfigurationSync {
        server_id: String,
        server: String,
        revision: i64,
        status: ConfigurationSyncStatus,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigurationSyncStatus {
    Pending,
    Applied,
    Conflict,
    Failed,
    Unconfirmed,
}

impl ClientNotice {
    pub fn message(&self) -> &'static str {
        match self {
            Self::CredentialCleanupPending => {
                "Old credential cleanup is pending. Unlock the system credential store if needed; remote-codex will retry on a later command."
            }
            Self::ConfigurationSync {
                status: ConfigurationSyncStatus::Pending,
                ..
            } => "Server settings saved locally. Remote synchronization is pending.",
            Self::ConfigurationSync {
                status: ConfigurationSyncStatus::Applied,
                ..
            } => "Server settings applied remotely.",
            Self::ConfigurationSync {
                status: ConfigurationSyncStatus::Conflict,
                ..
            } => {
                "Server settings were saved locally, but the remote configuration revision conflicts with them."
            }
            Self::ConfigurationSync {
                status: ConfigurationSyncStatus::Failed,
                ..
            } => "Server settings were saved locally. Remote synchronization could not complete.",
            Self::ConfigurationSync {
                status: ConfigurationSyncStatus::Unconfirmed,
                ..
            } => "Server settings were saved locally. Remote application could not be confirmed.",
        }
    }
}

pub type NoticeHandler = Arc<dyn Fn(ClientNotice) + Send + Sync>;

impl State {
    pub(super) async fn cleanup_credentials(&self) {
        let result = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            let vault = NativeVault::new(&self.store.installation_id().await?);
            credentials::cleanup(&self.store, &vault).await
        })
        .await;
        if !matches!(result, Ok(Ok(true)))
            && !self.cleanup_warned.swap(true, Ordering::Relaxed)
            && let Some(notice) = &self.options.notice
        {
            notice(ClientNotice::CredentialCleanupPending);
        }
    }
}
