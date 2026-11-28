use super::Client;
use crate::{ClientError, Result, connection::SshEndpoint};
use std::{os::unix::fs::symlink, path::Path};

impl Client {
    /// Register an already running loopback service for desktop transport tests.
    pub async fn register_desktop_fixture(
        &self,
        run: &Path,
        port: u16,
        codex: Option<&Path>,
        name: Option<&str>,
        identity: Option<&Path>,
    ) -> Result<()> {
        let store = &self.0.store;
        let endpoint = SshEndpoint::parse("127.0.0.1", Some(port))?;
        let record = store
            .save_connection(&endpoint, Some(name.unwrap_or("Fixture SSH")))
            .await?;
        let default_identity = run.join("fixture-ssh/client");
        store
            .set_ssh_options(
                &record.id,
                Some(identity.unwrap_or(&default_identity)),
                None,
            )
            .await?;
        // Keep the versioned path expected for an already-provisioned server.
        // The fixture uses the host build of the same service over real OpenSSH.
        let directory = run.join("fixture-ssh").join(&self.0.options.service.sha256);
        std::fs::create_dir_all(&directory)?;
        let program = directory.join("remote-codex-server");
        let binary = std::env::current_exe()?.with_file_name("remote-codex-server");
        if !program.exists() {
            symlink(binary, &program)?;
        }
        let root = run.join("fixture-ssh/service");
        let path = |value: &Path| {
            value
                .to_str()
                .map(str::to_owned)
                .ok_or(ClientError::RemoteResponse)
        };
        if let Some(codex) = codex {
            let revision = store.config_snapshot(&record.id).await?.revision;
            store
                .set_many_config(
                    &record.id,
                    &[("execution.codex_path".into(), path(codex)?)],
                    revision,
                )
                .await?;
        }
        let revision = store.config_snapshot(&record.id).await?.revision;
        store
            .set_service_installation(&record.id, &path(&program)?, &path(&root)?, revision)
            .await
    }
}
