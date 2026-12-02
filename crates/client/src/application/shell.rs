use crate::{ClientError, Result, remote::Remote, workspace_lock::WorkspaceLock};
use std::sync::Arc;

#[cfg(windows)]
#[path = "shell_windows.rs"]
mod native;
#[path = "shell_unix.rs"]
mod openssh;

pub(super) async fn open(
    remote: Arc<Remote>,
    path: &str,
    columns: u16,
    rows: u16,
    workspace_lock: WorkspaceLock,
) -> Result<ShellHandle> {
    #[cfg(windows)]
    dimensions(columns, rows)?;
    let script = format!(
        "cd -- {} && exec \"${{SHELL:-/bin/sh}}\" -l",
        crate::ssh::quote(path)?
    );
    let endpoint = &remote.server.endpoint;
    #[cfg(unix)]
    let shell = Shell::OpenSsh(openssh::open_command(
        remote.ssh.command(endpoint, Some(&script), true),
        columns,
        rows,
        workspace_lock,
    )?);
    #[cfg(windows)]
    let shell = match remote.ssh.terminal_command(endpoint, &script)? {
        Some(command) => Shell::OpenSsh(openssh::open_command(
            command,
            columns,
            rows,
            workspace_lock,
        )?),
        None => Shell::Native(native::open(&remote, &script, columns, rows, workspace_lock).await?),
    };
    Ok(ShellHandle {
        shell,
        path: path.into(),
        remote,
    })
}

fn dimensions(columns: u16, rows: u16) -> Result<()> {
    if !(2..=500).contains(&columns) || !(2..=300).contains(&rows) {
        return Err(ClientError::Argument("Invalid terminal dimensions."));
    }
    Ok(())
}

enum Shell {
    OpenSsh(openssh::OpenSshShell),
    #[cfg(windows)]
    Native(native::NativeShell),
}

pub struct ShellHandle {
    shell: Shell,
    path: String,
    remote: Arc<Remote>,
}

impl ShellHandle {
    pub fn is_closed(&self) -> bool {
        match &self.shell {
            Shell::OpenSsh(handle) => handle.is_closed(),
            #[cfg(windows)]
            Shell::Native(handle) => handle.is_closed(),
        }
    }

    pub fn initial_path(&self) -> &str {
        &self.path
    }

    pub fn server(&self) -> &str {
        &self.remote.server.name
    }

    pub async fn next(&self) -> Option<ShellEvent> {
        match &self.shell {
            Shell::OpenSsh(handle) => handle.next().await,
            #[cfg(windows)]
            Shell::Native(handle) => handle.next().await,
        }
    }

    pub fn write(&self, bytes: &[u8]) -> Result<()> {
        match &self.shell {
            Shell::OpenSsh(handle) => handle.write(bytes),
            #[cfg(windows)]
            Shell::Native(handle) => handle.write(bytes),
        }
    }

    pub fn resize(&self, columns: u16, rows: u16) -> Result<()> {
        match &self.shell {
            Shell::OpenSsh(handle) => handle.resize(columns, rows),
            #[cfg(windows)]
            Shell::Native(handle) => handle.resize(columns, rows),
        }
    }

    pub fn close(&self) {
        match &self.shell {
            Shell::OpenSsh(handle) => handle.close(),
            #[cfg(windows)]
            Shell::Native(handle) => handle.close(),
        }
    }
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ShellEvent {
    Output { bytes: Vec<u8> },
    Closed { code: Option<u32> },
}
