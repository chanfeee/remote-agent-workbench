use super::State;
use crate::credentials::{self, NativeVault};
use std::sync::{Arc, atomic::Ordering};

/// Notices contain no credential values, references or raw vault diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "code")]
pub enum ClientNotice {
    #[serde(rename = "CREDENTIAL_CLEANUP_PENDING")]
    CredentialCleanupPending,
    #[serde(rename = "CONFIGURATION_SYNC_PENDING")]
    ConfigurationSyncPending,
    #[serde(rename = "CONFIGURATION_SYNC_APPLIED")]
    ConfigurationSyncApplied,
    #[serde(rename = "CONFIGURATION_SYNC_CONFLICT")]
    ConfigurationSyncConflict,
    #[serde(rename = "CONFIGURATION_SYNC_FAILED")]
    ConfigurationSyncFailed,
}

impl ClientNotice {
    pub fn message(&self) -> &'static str {
        match self {
            Self::CredentialCleanupPending => {
                "Old credential cleanup is pending. Unlock the system credential store if needed; remote-codex will retry on a later command."
            }
            Self::ConfigurationSyncPending => {
                "Server settings saved locally. Remote synchronization is pending."
            }
            Self::ConfigurationSyncApplied => "Server settings applied remotely.",
            Self::ConfigurationSyncConflict => {
                "Server settings were saved locally, but the remote configuration revision conflicts with them."
            }
            Self::ConfigurationSyncFailed => {
                "Server settings were saved locally. Remote synchronization could not complete."
            }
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
