use super::{Client, ConnectionSlot, ServerStatus, State};
#[cfg(unix)]
use crate::ssh::{ConnectOptions, SshTransport};
use crate::{ClientError, Result, connection::SshEndpoint, remote::Remote, servers};
use serde::Serialize;
#[cfg(unix)]
use std::process::Stdio;
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Debug, Serialize)]
pub struct ServerSummary {
    pub id: String,
    pub name: String,
    pub endpoint: SshEndpoint,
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
    pub identity: Option<PathBuf>,
    pub install_key: bool,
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
        let refresh =
            servers::status::refresh(&state.store, selected, state.options.ssh_config.clone())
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
        SshEndpoint::parse(&request.address, request.port)?;
        if request.install_key && !state.options.interactive {
            return Err(ClientError::Argument(
                "install-key requires an interactive terminal; supply an existing identity for unattended initialization",
            ));
        }
        if state.options.service.bytes.is_empty() {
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
                    identity: request.identity,
                    ssh_config: state.options.ssh_config.clone(),
                    install_key: request.install_key,
                    interactive: state.options.interactive,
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
        remote.synchronize(&state.store).await?;
        let record = summary(remote.server.clone());
        state.cache_connection(remote).await?;
        Ok(record)
    }

    pub async fn remove(&self, name: &str, revoke_key: bool) -> Result<()> {
        let state = &self.client.0;
        let record = state.store.find_connection(name).await?;
        let _lock = crate::workspace_lock::WorkspaceLock::acquire(
            &state.directory,
            &record.id,
            None,
            true,
        )?;
        if revoke_key {
            let remote = Remote::connect_running(
                &state.store,
                record.clone(),
                state.options.ssh_config.clone(),
                !state.options.interactive,
            )
            .await?;
            let result = servers::keys::revoke(&remote.ssh, &record.endpoint, &remote.access).await;
            remote.close().await?;
            result?;
        }
        state.store.remove_server(&record.id).await?;
        state.evict_connection(&record.id).await;
        state.cleanup_credentials().await;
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
                identity_file: access.identity_file,
                batch: false,
                credentials: Some(crate::ssh::credentials::Credentials::saved(
                    &state.store,
                    &record.id,
                )),
            },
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

impl State {
    pub(super) fn connection_slot(&self, server_id: &str) -> Result<ConnectionSlot> {
        let mut connections = self
            .connections
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?;
        self.ensure_open()?;
        Ok(connections.entry(server_id.into()).or_default().clone())
    }

    async fn cache_connection(&self, remote: Remote) -> Result<()> {
        let slot = self.connection_slot(&remote.server.id)?;
        let mut connection = slot.lock().await;
        self.ensure_open()?;
        *connection = Some(Arc::new(remote));
        Ok(())
    }

    async fn evict_connection(&self, server_id: &str) {
        let slot = self
            .connections
            .lock()
            .ok()
            .and_then(|mut connections| connections.remove(server_id));
        if let Some(slot) = slot {
            close_connection(slot).await;
        }
    }

    pub(super) async fn close_connections(&self) {
        let connections = self
            .connections
            .lock()
            .map(|mut connections| std::mem::take(&mut *connections))
            .unwrap_or_default();
        for slot in connections.into_values() {
            close_connection(slot).await;
        }
    }
}

async fn close_connection(slot: ConnectionSlot) {
    let remote = slot.lock().await.take();
    if let Some(remote) = remote
        && let Ok(remote) = Arc::try_unwrap(remote)
    {
        let _ = remote.close().await;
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

    #[tokio::test]
    async fn server_connection_slots_are_reused_until_eviction_or_shutdown() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let client = Client::open(super::super::ClientOptions {
            data_dir: Some(directory.path().join("state")),
            ..Default::default()
        })
        .await?;
        let state = &client.0;
        let first = state.connection_slot("first")?;
        let second = state.connection_slot("second")?;
        assert!(Arc::ptr_eq(&first, &state.connection_slot("first")?));
        assert!(!Arc::ptr_eq(&first, &second));

        state.evict_connection("first").await;
        assert!(!Arc::ptr_eq(&first, &state.connection_slot("first")?));
        assert!(Arc::ptr_eq(&second, &state.connection_slot("second")?));

        client.close().await;
        assert!(state.connections.lock().is_ok_and(|map| map.is_empty()));
        assert!(state.connection_slot("second").is_err());
        Ok(())
    }
}
