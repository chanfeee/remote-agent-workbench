use super::ConnectOptions;
#[cfg(unix)]
use super::base_command;
use crate::ClientError;
use crate::{Result, connection::SshEndpoint};
use serde::Serialize;
use std::{process::Stdio, time::Duration};
use tokio::process::Command;

/// Bind credentials to the effective SSH identity as well as the saved alias.
#[derive(Serialize)]
pub(crate) struct Target {
    pub(super) hostname: String,
    pub(super) user: String,
    pub(super) port: u16,
}

impl Target {
    pub(crate) async fn resolve(options: &ConnectOptions, endpoint: &SshEndpoint) -> Result<Self> {
        #[cfg(windows)]
        let command = {
            if !options.uses_windows_openssh() {
                return Ok(super::windows::config::Config::load(options, endpoint)?.target);
            }
            let program = super::windows::openssh_program()?;
            super::openssh::windows_base_command(
                &program,
                options,
                endpoint,
                super::ssh_home().as_deref(),
            )
        };
        #[cfg(unix)]
        let command = base_command(options, endpoint);

        let output = tokio::time::timeout(
            Duration::from_secs(15),
            config_query(command, endpoint).output(),
        )
        .await
        .map_err(|_| ClientError::Timeout)??;
        if !output.status.success() {
            return Err(super::diagnostics::connection_error(
                output.status.code().unwrap_or(255),
                &String::from_utf8_lossy(&output.stderr),
            ));
        }
        let config = String::from_utf8(output.stdout).map_err(|_| ClientError::RemoteResponse)?;
        let field = |name: &str| -> Result<&str> {
            config
                .lines()
                .find_map(|line| line.strip_prefix(name))
                .filter(|value| !value.is_empty() && !value.chars().any(char::is_control))
                .ok_or(ClientError::RemoteResponse)
        };
        let port = field("port ")?
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or(ClientError::RemoteResponse)?;
        Ok(Self {
            hostname: field("hostname ")?.into(),
            user: field("user ")?.into(),
            port,
        })
    }

    pub(crate) fn binding(&self) -> Result<String> {
        Ok(serde_json::to_string(self)?)
    }

    pub(super) fn password_prompt(&self) -> String {
        format!("{}@{}'s password: ", self.user, self.hostname)
    }

    #[cfg(unix)]
    pub(super) fn pin(&self, command: &mut Command) {
        command
            .arg("-o")
            .arg(format!("Hostname={}", self.hostname))
            .arg("-l")
            .arg(&self.user)
            .arg("-p")
            .arg(self.port.to_string());
    }
}

pub(super) fn config_query(mut command: Command, endpoint: &SshEndpoint) -> Command {
    command
        .args(["-G", "--"])
        .arg(endpoint.host())
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}
