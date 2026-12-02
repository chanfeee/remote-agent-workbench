use super::{ClientOptions, ServerService};
use crate::{Result, servers, ssh::ConnectOptions};
use zeroize::Zeroizing;

impl ClientOptions {
    pub(super) fn check_ssh_password_saving(&self) -> Result<()> {
        if self.disable_saved_ssh_passwords {
            return Err(crate::ClientError::Unsupported(
                "saving SSH passwords is disabled in this client",
            ));
        }
        Ok(())
    }
}

#[derive(serde::Serialize)]
pub struct ServerAuthentication {
    pub password_saved: bool,
}

impl ServerService {
    pub async fn authentication(&self, name: &str) -> Result<ServerAuthentication> {
        let store = &self.client.0.store;
        let record = store.find_connection(name).await?;
        Ok(ServerAuthentication {
            password_saved: store.ssh_credential(&record.id).await?.is_some(),
        })
    }
    /// Validate and save a password without reinstalling the execution environment.
    pub async fn save_password(&self, name: &str, password: Zeroizing<String>) -> Result<()> {
        let state = &self.client.0;
        state.options.check_ssh_password_saving()?;
        let record = state.store.find_connection(name).await?;
        let access = state.store.server_access(&record.id).await?;
        state.progress(crate::progress::PrepareEvent::Stage(
            crate::progress::PrepareStage::ConnectSsh,
        ));
        let result = servers::authentication::connect(
            &state.store,
            &record,
            ConnectOptions {
                interaction: state.options.authentication.clone(),
                config: state.options.ssh_config.clone().or(access.ssh_config),
                batch: !state.options.interactive,
                credentials: None,
                ..Default::default()
            }
            .for_server(&state.store, &record.id)
            .await?,
            Some(password),
        )
        .await;
        state.cleanup_credentials().await;
        result?.close().await
    }

    /// Forget the stored password locally; existing authenticated connections remain open.
    pub async fn forget_password(&self, name: &str) -> Result<()> {
        let state = &self.client.0;
        let record = state.store.find_connection(name).await?;
        state.store.forget_ssh_credentials(&record.id).await?;
        state.cleanup_credentials().await;
        Ok(())
    }
}
