use super::{Client, ServerStatus};
#[cfg(unix)]
use crate::ssh::{ConnectOptions, SshTransport};
use crate::{ClientError, Result, connection::SshEndpoint, servers};
use serde::Serialize;
#[cfg(unix)]
use std::process::Stdio;

#[derive(Clone, Debug, Serialize)]
pub struct ServerSummary {
    pub id: String,
    pub name: String,
    pub endpoint: SshEndpoint,
}

#[derive(Clone, Debug, Serialize)]
pub struct TrustedIdentity {
    pub server: String,
    pub identity: String,
    pub rebound_sessions: u64,
}

#[derive(Debug, Serialize)]
pub struct ServerList {
    pub servers: Vec<ServerSummary>,
    pub refresh: Vec<ServerStatus>,
}

pub struct AddServer {
    pub name: String,
    pub address: String,
    pub port: Option<u16>,
    pub settings: Vec<(String, String)>,
    /// Save this password in the local OS vault after verifying it with SSH.
    pub password: Option<zeroize::Zeroizing<String>>,
}

pub struct ServerService {
    pub(super) client: Client,
}

impl ServerService {
    pub async fn terminal(
        &self,
        name: &str,
        columns: u16,
        rows: u16,
    ) -> Result<super::ShellHandle> {
        let state = &self.client.0;
        state.ensure_open()?;
        let record = state.store.find_connection(name).await?;
        let lock = crate::workspace_lock::WorkspaceLock::acquire(
            &state.directory,
            &record.id,
            None,
            false,
        )?;
        let remote = state.connect(record).await?;
        let path = remote.identity.home.clone();
        if !remote_codex_core::path::absolute(&path) {
            return Err(ClientError::Argument(
                "Remote home directory is unavailable.",
            ));
        }
        super::shell::open(remote, &path, columns, rows, lock).await
    }

    pub async fn saved(&self) -> Result<Vec<ServerSummary>> {
        Ok(self
            .client
            .0
            .store
            .list_connections()
            .await?
            .into_iter()
            .map(summary)
            .collect())
    }

    pub async fn find(&self, name: &str) -> Result<ServerSummary> {
        Ok(summary(self.client.0.store.find_connection(name).await?))
    }

    pub async fn list(&self, selected: Option<&str>) -> Result<ServerList> {
        let state = &self.client.0;
        let refresh = servers::status::refresh(
            &state.store,
            &state.connections,
            selected,
            state.options.ssh_config.clone(),
            !state.options.disable_saved_ssh_passwords,
        )
        .await?;
        let servers = match selected {
            Some(name) => vec![self.find(name).await?],
            None => self.saved().await?,
        };
        Ok(ServerList { servers, refresh })
    }

    pub async fn add(&self, request: AddServer) -> Result<ServerSummary> {
        let state = &self.client.0;
        state.ensure_open()?;
        if request.password.is_some() {
            state.options.check_ssh_password_saving()?;
        }
        SshEndpoint::parse(&request.address, request.port)?;
        if state.options.service.bytes().is_empty() {
            return Err(ClientError::Argument(
                "service bundle missing; follow Build from source in CONTRIBUTING.md",
            ));
        }
        let program = state.program().await?;
        let native = remote_codex_adapter::program::inspect(&program).await?;
        let prepared = crate::ssh::interaction::scope(
            state.options.authentication.clone(),
            servers::add(
                &state.store,
                &state.directory,
                servers::AddServer {
                    name: &request.name,
                    codex_version: &native.version,
                    address: &request.address,
                    port: request.port,
                    settings: &request.settings,
                    ssh_config: state.options.ssh_config.clone(),
                    interactive: state.options.interactive,
                    use_saved_passwords: !state.options.disable_saved_ssh_passwords,
                    password: request.password,
                },
                state.bundle(),
                |event| state.progress(event),
            ),
        )
        .await;
        state.cleanup_credentials().await;
        let remote = prepared?;
        state.progress(crate::progress::PrepareEvent::Stage(
            crate::progress::PrepareStage::Synchronize,
        ));
        Box::pin(remote.synchronize(&state.store)).await?;
        let record = summary(remote.server.clone());
        state.cache_connection(remote).await?;
        Ok(record)
    }

    pub async fn update(
        &self,
        name: &str,
        next_name: &str,
        address: &str,
        port: Option<u16>,
    ) -> Result<ServerSummary> {
        let state = &self.client.0;
        state.ensure_open()?;
        let record = state.store.find_connection(name).await?;
        // Commit catalog edits while file handles are open; exclude trust and removal.
        let _lock = crate::workspace_lock::WorkspaceLock::acquire(
            &state.directory,
            &record.id,
            None,
            false,
        )?;
        let endpoint = SshEndpoint::parse(address, port)?;
        let (updated, endpoint_changed) = state
            .store
            .update_connection(&record.id, next_name, &endpoint)
            .await?;
        // Cached remotes also supply the display name to new handles.
        if endpoint_changed {
            let eviction = state.connections.evict_connection(&record.id).await;
            state.cleanup_credentials().await;
            eviction?;
        } else if record.name != updated.name {
            self.rename_cached(&record.id, &updated.name).await;
        }
        Ok(summary(updated))
    }

    pub async fn evict_cached(&self, server_id: &str) -> Result<()> {
        self.client.0.connections.evict_connection(server_id).await
    }

    pub async fn rename_cached(&self, server_id: &str, next_name: &str) {
        self.client
            .0
            .connections
            .rename_cached(server_id, next_name)
            .await;
    }

    pub async fn trust_identity(&self, name: &str) -> Result<TrustedIdentity> {
        let state = &self.client.0;
        state.ensure_open()?;
        let record = state.store.find_connection(name).await?;
        let _lock = crate::workspace_lock::WorkspaceLock::acquire(
            &state.directory,
            &record.id,
            None,
            true,
        )?;
        state.connections.evict_connection(&record.id).await?;
        let remote = crate::ssh::interaction::scope(
            state.options.authentication.clone(),
            servers::ensure(
                &state.store,
                record,
                state.options.ssh_config.clone(),
                state.options.interactive,
                !state.options.disable_saved_ssh_passwords,
                false,
                state.bundle(),
                |event| state.progress(event),
            ),
        )
        .await?;
        let root = remote
            .access
            .service_root
            .as_deref()
            .ok_or(ClientError::RemoteResponse)?;
        let rebound_sessions = state
            .store
            .trust_remote_identity(&remote.server.id, &remote.identity.identity, root)
            .await?;
        let trusted = TrustedIdentity {
            server: remote.server.name.clone(),
            identity: remote.identity.identity.clone(),
            rebound_sessions,
        };
        state.progress(crate::progress::PrepareEvent::Stage(
            crate::progress::PrepareStage::Synchronize,
        ));
        Box::pin(remote.synchronize(&state.store)).await?;
        state.cache_connection(remote).await?;
        Ok(trusted)
    }

    pub async fn remove(&self, name: &str) -> Result<()> {
        let state = &self.client.0;
        let record = state.store.find_connection(name).await?;
        let _lock = crate::workspace_lock::WorkspaceLock::acquire(
            &state.directory,
            &record.id,
            None,
            true,
        )?;
        state.store.remove_server(&record.id).await?;
        let eviction = state.connections.evict_connection(&record.id).await;
        state.cleanup_credentials().await;
        eviction?;
        Ok(())
    }

    pub async fn workspaces(&self, name: &str) -> Result<Vec<String>> {
        let record = self.client.0.store.find_connection(name).await?;
        self.client.0.store.workspaces(&record.id).await
    }

    #[cfg(unix)]
    pub async fn shell(&self, name: &str, path: Option<&str>) -> Result<()> {
        let state = &self.client.0;
        if !state.options.interactive {
            return Err(ClientError::Argument(
                "shell requires an interactive terminal",
            ));
        }
        let command = match path {
            Some(path) => {
                if !path.starts_with('/') || path.chars().any(char::is_control) {
                    return Err(ClientError::Argument(
                        "shell --path requires a remote absolute directory",
                    ));
                }
                Some(format!(
                    "cd -- {} && exec \"${{SHELL:-/bin/sh}}\" -l",
                    crate::ssh::quote(path)?
                ))
            }
            None => None,
        };
        let record = state.store.find_connection(name).await?;
        let access = state.store.server_access(&record.id).await?;
        let ssh = SshTransport::connect_with(
            ConnectOptions {
                interaction: crate::ssh::interaction::current(),
                config: state.options.ssh_config.clone().or(access.ssh_config),
                batch: false,
                credentials: (!state.options.disable_saved_ssh_passwords)
                    .then(|| crate::ssh::credentials::Credentials::saved(&state.store, &record.id)),
                ..Default::default()
            }
            .for_server(&state.store, &record.id)
            .await?,
            &record.endpoint,
        )
        .await?;
        let result = ssh
            .command(&record.endpoint, command.as_deref(), true)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .await;
        ssh.close().await?;
        let status = result?;
        if !status.success() {
            return Err(ClientError::Ssh(status.code().unwrap_or(255)));
        }
        Ok(())
    }
}

fn summary(record: crate::store::ConnectionRecord) -> ServerSummary {
    ServerSummary {
        id: record.id,
        name: record.name,
        endpoint: record.endpoint,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::ClientOptions;
    use std::mem::size_of_val;

    #[tokio::test]
    async fn server_connection_futures_stay_small() -> Result<()> {
        let root = tempfile::tempdir()?;
        let client = Client::open(ClientOptions {
            data_dir: Some(root.path().join("state")),
            ..Default::default()
        })
        .await?;
        let state = &client.0;
        let server = client.servers();
        let address = "stack-test.invalid";
        let name = "stack-test";
        let record = state
            .store
            .save_connection(&SshEndpoint::parse(address, None)?, Some(name))
            .await?;

        let add = servers::add(
            &state.store,
            &state.directory,
            servers::AddServer {
                name,
                codex_version: "",
                address,
                port: None,
                settings: &[],
                ssh_config: None,
                interactive: false,
                use_saved_passwords: false,
                password: None,
            },
            state.bundle(),
            |_| {},
        );
        let ensure = servers::ensure(
            &state.store,
            record,
            None,
            false,
            false,
            true,
            state.bundle(),
            |_| {},
        );
        let service_add = server.add(AddServer {
            name: name.into(),
            address: address.into(),
            port: None,
            settings: Vec::new(),
            password: None,
        });
        let trust = server.trust_identity(name);

        for (name, bytes) in [
            ("servers::add", size_of_val(&add)),
            ("servers::ensure", size_of_val(&ensure)),
            ("ServerService::add", size_of_val(&service_add)),
            ("ServerService::trust_identity", size_of_val(&trust)),
        ] {
            assert!(bytes <= 16 * 1024, "{name} future is {bytes} bytes");
        }
        Ok(())
    }
}
