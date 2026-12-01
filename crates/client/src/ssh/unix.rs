use super::{ConnectOptions, SshHealth, SshTransport, base_command, interaction, master};
use crate::{Result, connection::SshEndpoint};
use std::{process::Stdio, sync::atomic::Ordering};
use tokio::process::Command;

impl SshTransport {
    pub(crate) async fn execute(
        &self,
        endpoint: &SshEndpoint,
        command: &str,
    ) -> Result<super::SshProcess> {
        if self.closed.load(Ordering::Acquire) {
            return Err(crate::ClientError::Argument("SSH transport is closed"));
        }
        let child = self
            .command(endpoint, Some(command), false)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        super::SshProcess::from_child(child)
    }
    pub(crate) async fn connect_with(
        mut options: ConnectOptions,
        endpoint: &SshEndpoint,
    ) -> Result<Self> {
        endpoint.validate()?;
        if options.interaction.is_none() {
            options.interaction = interaction::current();
        }
        let socket_dir = tempfile::Builder::new()
            .prefix("rc-ssh-")
            .tempdir_in("/tmp")?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(socket_dir.path(), std::fs::Permissions::from_mode(0o700))?;
        let master = master::start(
            &options,
            endpoint,
            &socket_dir.path().join("control"),
            !options.batch,
        )
        .await?;
        Ok(Self {
            options,
            closed: std::sync::atomic::AtomicBool::new(false),
            socket_dir,
            master: tokio::sync::Mutex::new(master),
        })
    }

    pub(crate) async fn ensure_connected(
        &self,
        endpoint: &SshEndpoint,
        interactive: bool,
    ) -> Result<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(crate::ClientError::Argument("SSH transport is closed"));
        }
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
        let mut current = self.master.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return Err(crate::ClientError::Argument("SSH transport is closed"));
        }
        let socket = self.socket_dir.path().join("control");
        if current.alive()? && socket.try_exists()? {
            return Ok(());
        }
        current.stop().await?;
        match std::fs::remove_file(&socket) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let options = self.options.for_reconnect(interactive, silent);
        *current = master::start(&options, endpoint, &socket, interactive).await?;
        Ok(())
    }

    pub(crate) fn health(&self) -> SshHealth {
        if self.closed.load(Ordering::Acquire) || !self.socket_dir.path().join("control").exists() {
            return SshHealth::Unhealthy;
        }
        match self
            .master
            .try_lock()
            .map(|mut master| master.alive().unwrap_or(false))
        {
            Ok(true) => SshHealth::Healthy,
            Ok(false) => SshHealth::Unhealthy,
            Err(_) => SshHealth::Busy,
        }
    }

    pub(crate) async fn close(self) -> Result<()> {
        if self.closed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        self.master.into_inner().close().await
    }

    pub(crate) async fn shutdown(&self) -> Result<()> {
        if self.closed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        self.master.lock().await.stop().await
    }

    pub(crate) fn command(
        &self,
        endpoint: &SshEndpoint,
        remote: Option<&str>,
        terminal: bool,
    ) -> Command {
        let mut command = base_command(&self.options, endpoint);
        command
            .arg("-S")
            .arg(self.socket_dir.path().join("control"))
            .args([
                "-o",
                "ControlMaster=no",
                "-o",
                "BatchMode=yes",
                "-o",
                "ProxyCommand=false",
            ]);
        if terminal {
            command.arg("-tt");
        }
        command.arg("--").arg(endpoint.host());
        if let Some(remote) = remote {
            command.arg(remote);
        }
        command.kill_on_drop(true);
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    async fn live_transport() -> Result<(tempfile::TempDir, SshTransport)> {
        let root = tempfile::tempdir()?;
        let program = root.path().join("fake-ssh");
        super::super::test_executable(
            &program,
            r#"#!/bin/sh
set -eu
while test "$1" != --; do
    if test "$1" = -S; then socket=$2; shift 2; else shift; fi
done
: > "$socket"
exec /bin/sleep 60
"#,
        )?;
        let endpoint = SshEndpoint::parse("fixture.invalid", None)?;
        let options = ConnectOptions {
            config: Some("/dev/null".into()),
            batch: true,
            ..Default::default()
        };
        let transport = super::super::TEST_SSH
            .scope(program, SshTransport::connect_with(options, &endpoint))
            .await?;
        Ok((root, transport))
    }

    #[tokio::test]
    async fn live_master_reports_busy_when_its_health_lock_is_contended() -> Result<()> {
        let (_root, transport) = live_transport().await?;
        assert_eq!(transport.health(), SshHealth::Healthy);
        let master = transport.master.lock().await;
        assert_eq!(transport.health(), SshHealth::Busy);
        // Cache reuse stays conservative when the probe cannot inspect the child.
        assert!(!transport.healthy());
        drop(master);

        let mut master = transport.master.lock().await;
        master.stop().await?;
        drop(master);
        assert_eq!(transport.health(), SshHealth::Unhealthy);
        assert!(!transport.healthy());
        transport.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn missing_control_socket_is_unhealthy_even_while_the_master_lock_is_busy() -> Result<()>
    {
        let (_root, transport) = live_transport().await?;
        let master = transport.master.lock().await;
        std::fs::remove_file(transport.socket_dir.path().join("control"))?;
        assert_eq!(transport.health(), SshHealth::Unhealthy);
        drop(master);
        transport.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn reconnect_uses_scoped_authentication_unless_silent() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = crate::store::LocalStore::open(&root.path().join("state")).await?;
        let scoped: interaction::AuthenticationHandler = Arc::new(|_| Box::pin(async { Ok(None) }));
        let stored: interaction::AuthenticationHandler = Arc::new(|_| Box::pin(async { Ok(None) }));
        interaction::scope(Some(scoped.clone()), async {
            let ssh_config = std::path::PathBuf::from("/fixture/ssh/config");
            let mut options = ConnectOptions {
                config: Some(ssh_config.clone()),
                ..Default::default()
            };
            let reconnect = options.for_reconnect(false, false);
            assert!(reconnect.batch);
            assert_eq!(reconnect.config.as_ref(), Some(&ssh_config));
            assert!(
                reconnect
                    .interaction
                    .is_some_and(|handler| Arc::ptr_eq(&handler, &scoped))
            );
            assert!(options.for_reconnect(false, true).interaction.is_none());

            options.interaction = Some(stored.clone());
            let reconnect = options.for_reconnect(true, false);
            assert!(!reconnect.batch);
            assert!(
                reconnect
                    .interaction
                    .is_some_and(|handler| Arc::ptr_eq(&handler, &stored))
            );
            options.credentials = Some(crate::ssh::credentials::Credentials::saved(
                &store, "fixture",
            ));
            let silent = options.for_reconnect(false, true);
            assert!(silent.batch);
            assert!(silent.interaction.is_none());
            assert!(silent.credentials.is_some());
        })
        .await;
        store.close().await;
        Ok(())
    }
}
