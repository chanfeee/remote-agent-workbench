use super::{ConnectOptions, SshTransport, base_command, interaction, master};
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
        let options = self.options.for_reconnect(interactive, silent).await?;
        *current = master::start(&options, endpoint, &socket, interactive).await?;
        Ok(())
    }

    pub(crate) fn healthy(&self) -> bool {
        !self.closed.load(Ordering::Acquire)
            && self
                .master
                .try_lock()
                .is_ok_and(|mut master| master.alive().unwrap_or(false))
            && self.socket_dir.path().join("control").exists()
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

    #[tokio::test]
    async fn reconnect_uses_scoped_authentication_unless_silent() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = crate::store::LocalStore::open(&root.path().join("state")).await?;
        let endpoint = SshEndpoint::parse("fixture.invalid", None)?;
        let record = store.save_connection(&endpoint, Some("fixture")).await?;
        let scoped: interaction::AuthenticationHandler = Arc::new(|_| Box::pin(async { Ok(None) }));
        let stored: interaction::AuthenticationHandler = Arc::new(|_| Box::pin(async { Ok(None) }));
        let result = interaction::scope(Some(scoped.clone()), async {
            let mut options = ConnectOptions::default();
            let reconnect = options.for_reconnect(false, false).await?;
            assert!(reconnect.batch);
            assert!(
                reconnect
                    .interaction
                    .is_some_and(|handler| Arc::ptr_eq(&handler, &scoped))
            );
            assert!(
                options
                    .for_reconnect(false, true)
                    .await?
                    .interaction
                    .is_none()
            );

            options.interaction = Some(stored.clone());
            let reconnect = options.for_reconnect(true, false).await?;
            assert!(!reconnect.batch);
            assert!(
                reconnect
                    .interaction
                    .is_some_and(|handler| Arc::ptr_eq(&handler, &stored))
            );
            options.credentials = Some(crate::ssh::credentials::Credentials::saved(
                &store, &record.id,
            ));
            let before = store.config_snapshot(&record.id).await?;
            store
                .set_config(
                    &record.id,
                    "ssh.kerberos",
                    crate::config::ConfigInput::Plain("delegate"),
                    before.revision,
                )
                .await?;
            let silent = options.for_reconnect(false, true).await?;
            assert!(silent.batch);
            assert!(silent.interaction.is_none());
            assert!(silent.credentials.is_some());
            assert_eq!(silent.kerberos, crate::config::SshKerberos::Delegate);
            Ok(())
        })
        .await;
        store.close().await;
        result
    }
}
