mod authentication;
pub(super) mod config;
mod host_key;
mod stream;
use super::{ConnectOptions, SshHealth, SshProcess, SshTransport, diagnostics, openssh, ssh_home};
use crate::{ClientError, Result, connection::SshEndpoint};
use russh::client;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::sync::Mutex;

type Handle = client::Handle<host_key::Verifier>;
pub(super) struct Connection(Backend);

enum Backend {
    Native(Mutex<Handle>),
    OpenSsh(PathBuf),
}

pub(super) fn openssh_program() -> Result<PathBuf> {
    let system_root = std::env::var_os("SystemRoot");
    openssh::installed_windows_client(system_root.as_deref().map(Path::new))
}

async fn probe_openssh(
    program: &Path,
    options: &ConnectOptions,
    endpoint: &SshEndpoint,
) -> Result<()> {
    let output = tokio::time::timeout(
        Duration::from_secs(20),
        openssh::windows_command(
            program,
            options,
            endpoint,
            ssh_home().as_deref(),
            "true",
            false,
        )
        .stdin(Stdio::null())
        .output(),
    )
    .await
    .map_err(|_| ClientError::Timeout)??;
    if !output.status.success() {
        return Err(diagnostics::connection_error(
            output.status.code().unwrap_or(255),
            &String::from_utf8_lossy(&output.stderr),
        ));
    }
    Ok(())
}

pub(super) fn failure(error: impl std::fmt::Display) -> ClientError {
    remote_codex_protocol::Fault {
        code: "SSH_FAILED".into(),
        message: format!("SSH connection failed: {error}"),
        outcome_unknown: true,
    }
    .into()
}

async fn connect(options: &ConnectOptions, endpoint: &SshEndpoint) -> Result<Handle> {
    let options = ConnectOptions {
        batch: options.batch && options.interaction.is_none(),
        ..options.clone()
    };
    let resolved = config::Config::load(&options, endpoint)?;
    let verifier = host_key::Verifier::new(&resolved, options.interaction.clone());
    let config = Arc::new(client::Config {
        keepalive_interval: Some(Duration::from_secs(15)),
        keepalive_max: 4,
        ..Default::default()
    });
    let socket = tokio::time::timeout(
        Duration::from_secs(15),
        tokio::net::TcpStream::connect((resolved.target.hostname.as_str(), resolved.target.port)),
    )
    .await
    .map_err(|_| ClientError::Timeout)??;
    // Host identity confirmation is interactive; the TCP connection deadline must
    // not expire while the user is reviewing the fingerprint.
    let mut handle = tokio::time::timeout(
        Duration::from_secs(300),
        Box::pin(client::connect_stream(config, socket, verifier)),
    )
    .await
    .map_err(|_| ClientError::Timeout)?
    .map_err(failure)?;
    Box::pin(authentication::authenticate(
        &mut handle,
        &resolved,
        &options,
        endpoint,
    ))
    .await?;
    Ok(handle)
}

impl SshTransport {
    pub(crate) async fn connect_with(
        mut options: ConnectOptions,
        endpoint: &SshEndpoint,
    ) -> Result<Self> {
        endpoint.validate()?;
        if options.interaction.is_none() {
            options.interaction = super::interaction::current();
        }
        let connection = if options.uses_windows_openssh() {
            let program = openssh_program()?;
            Box::pin(probe_openssh(&program, &options, endpoint)).await?;
            Backend::OpenSsh(program)
        } else {
            Backend::Native(Mutex::new(Box::pin(connect(&options, endpoint)).await?))
        };
        Ok(Self {
            options,
            closed: std::sync::atomic::AtomicBool::new(false),
            connection: Connection(connection),
        })
    }
    pub(crate) async fn ensure_connected(
        &self,
        endpoint: &SshEndpoint,
        interactive: bool,
    ) -> Result<()> {
        self.reconnect(endpoint, interactive, false).await
    }

    pub(crate) async fn ensure_connected_silent(&self, endpoint: &SshEndpoint) -> Result<()> {
        self.reconnect(endpoint, false, true).await
    }

    async fn reconnect(
        &self,
        endpoint: &SshEndpoint,
        interactive: bool,
        silent: bool,
    ) -> Result<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(ClientError::Argument("SSH transport is closed"));
        }
        let handle = match &self.connection.0 {
            Backend::Native(handle) => handle,
            Backend::OpenSsh(program) => {
                return Box::pin(probe_openssh(program, &self.options, endpoint)).await;
            }
        };
        let mut handle = handle.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return Err(ClientError::Argument("SSH transport is closed"));
        }
        if handle.is_closed() {
            let options = self.options.for_reconnect(interactive, silent);
            *handle = Box::pin(connect(&options, endpoint)).await?;
        }
        Ok(())
    }
    pub(crate) fn health(&self) -> SshHealth {
        if self.closed.load(Ordering::Acquire) {
            return SshHealth::Unhealthy;
        }
        let Backend::Native(handle) = &self.connection.0 else {
            // Direct channels have no shared handle to probe.
            return SshHealth::Busy;
        };
        match handle.try_lock() {
            Ok(handle) if !handle.is_closed() => SshHealth::Healthy,
            Ok(_) => SshHealth::Unhealthy,
            Err(_) => SshHealth::Busy,
        }
    }

    pub(crate) async fn close(self) -> Result<()> {
        if self.closed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        if let Backend::Native(handle) = self.connection.0 {
            handle
                .into_inner()
                .disconnect(russh::Disconnect::ByApplication, "", "en")
                .await
                .map_err(failure)?;
        }
        Ok(())
    }

    pub(crate) async fn shutdown(&self) -> Result<()> {
        if self.closed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        if let Backend::Native(handle) = &self.connection.0 {
            handle
                .lock()
                .await
                .disconnect(russh::Disconnect::ByApplication, "", "en")
                .await
                .map_err(failure)?;
        }
        Ok(())
    }

    pub(crate) fn terminal_command(
        &self,
        endpoint: &SshEndpoint,
        command: &str,
    ) -> Result<Option<tokio::process::Command>> {
        if self.closed.load(Ordering::Acquire) {
            return Err(ClientError::Argument("SSH transport is closed"));
        }
        Ok(match &self.connection.0 {
            Backend::Native(_) => None,
            Backend::OpenSsh(program) => Some(openssh::windows_command(
                program,
                &self.options,
                endpoint,
                ssh_home().as_deref(),
                command,
                true,
            )),
        })
    }

    pub(crate) async fn execute(
        &self,
        endpoint: &SshEndpoint,
        command: &str,
    ) -> Result<SshProcess> {
        if self.closed.load(Ordering::Acquire) {
            return Err(ClientError::Argument("SSH transport is closed"));
        }
        let handle = match &self.connection.0 {
            Backend::Native(handle) => handle,
            Backend::OpenSsh(program) => {
                let remote = format!("printf '\\000' || exit\n{command}");
                let command = openssh::windows_command(
                    program,
                    &self.options,
                    endpoint,
                    ssh_home().as_deref(),
                    &remote,
                    false,
                );
                return openssh::open_channel(command).await;
            }
        };
        let handle = handle.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return Err(ClientError::Argument("SSH transport is closed"));
        }
        let channel = handle.channel_open_session().await.map_err(failure)?;
        channel.exec(true, command).await.map_err(failure)?;
        Ok(stream::process(channel))
    }
    pub(crate) async fn pty(
        &self,
        command: &str,
        columns: u16,
        rows: u16,
    ) -> Result<russh::Channel<client::Msg>> {
        if self.closed.load(Ordering::Acquire) {
            return Err(ClientError::Argument("SSH transport is closed"));
        }
        let Backend::Native(handle) = &self.connection.0 else {
            return Err(ClientError::Argument(
                "Native SSH terminal requires the native transport",
            ));
        };
        let handle = handle.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return Err(ClientError::Argument("SSH transport is closed"));
        }
        let channel = handle.channel_open_session().await.map_err(failure)?;
        channel
            .request_pty(
                true,
                "xterm-256color",
                u32::from(columns),
                u32::from(rows),
                0,
                0,
                &[],
            )
            .await
            .map_err(failure)?;
        channel.exec(true, command).await.map_err(failure)?;
        Ok(channel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of_val;

    #[test]
    fn windows_ssh_connection_futures_stay_small() -> Result<()> {
        let endpoint = SshEndpoint::parse("stack-test.invalid", None)?;
        let options = ConnectOptions::default();
        let native = connect(&options, &endpoint);
        let transport = SshTransport::connect_with(options.clone(), &endpoint);
        for (name, bytes) in [
            ("native SSH connect", size_of_val(&native)),
            ("SSH connect_with", size_of_val(&transport)),
        ] {
            assert!(bytes <= 16 * 1024, "{name} future is {bytes} bytes");
        }
        Ok(())
    }
}
