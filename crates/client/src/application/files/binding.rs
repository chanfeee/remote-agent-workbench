use super::FileHandle;
use crate::{
    ClientError, Result, application::State, connection::SshEndpoint, remote::Remote,
    store::ConnectionRecord,
};

/// The connection identity captured at the source of a native file window.
#[derive(Clone)]
pub struct FileServerBinding {
    id: String,
    endpoint: SshEndpoint,
    installation: String,
}

impl FileServerBinding {
    fn changed() -> ClientError {
        ClientError::RemoteFault(
            "FILE_SERVER_CHANGED".into(),
            "The file's server changed while opening. Open the file again from its current server."
                .into(),
            false,
        )
    }

    pub(super) async fn record(&self, state: &State, server: &str) -> Result<ConnectionRecord> {
        let record = state
            .store
            .connection_by_id(&self.id)
            .await
            .map_err(|error| {
                if matches!(error, ClientError::NotFound) {
                    Self::changed()
                } else {
                    error
                }
            })?;
        if record.name != server || record.endpoint != self.endpoint {
            return Err(Self::changed());
        }
        Ok(record)
    }

    pub(in crate::application) fn check_remote(&self, remote: &Remote) -> Result<()> {
        if remote.server.id != self.id
            || remote.server.endpoint != self.endpoint
            || remote.identity.identity != self.installation
        {
            return Err(Self::changed());
        }
        Ok(())
    }
}

impl FileHandle {
    pub fn server_binding(&self) -> Result<FileServerBinding> {
        self.ensure_open()?;
        Ok(FileServerBinding {
            id: self.server_id().to_owned(),
            endpoint: self.0.remote.server.endpoint.clone(),
            installation: self.remote_identity().to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{Client, ClientOptions};

    #[tokio::test]
    async fn bound_file_open_rejects_endpoint_edits_and_recreated_names_before_connecting()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let client = Client::open(ClientOptions {
            data_dir: Some(temp.path().join("store")),
            ..Default::default()
        })
        .await?;
        let state = &client.0;
        let address = SshEndpoint::parse("fixture@original.invalid", Some(2222))?;
        let changed_address = SshEndpoint::parse("fixture@different.invalid", Some(2222))?;
        let selected = state
            .store
            .save_connection(&address, Some("same-name"))
            .await?;
        let binding = FileServerBinding {
            id: selected.id.clone(),
            endpoint: address.clone(),
            installation: "fixture-installation".into(),
        };
        assert_eq!(binding.record(state, "same-name").await?.id, selected.id);

        state
            .store
            .update_connection(&selected.id, "same-name", &changed_address)
            .await?;
        let after_edit = client
            .servers()
            .bound_files("same-name", "/fixture", &binding)
            .await;
        assert!(matches!(after_edit, Err(error) if error.code() == "FILE_SERVER_CHANGED"));

        state.store.remove_server(&selected.id).await?;
        let replacement = state
            .store
            .save_connection(&address, Some("same-name"))
            .await?;
        assert_ne!(selected.id, replacement.id);
        let after_recreate = client
            .servers()
            .bound_files("same-name", "/fixture", &binding)
            .await;
        assert!(matches!(after_recreate, Err(error) if error.code() == "FILE_SERVER_CHANGED"));
        client.close().await;
        Ok(())
    }
}
