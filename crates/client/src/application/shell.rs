#[cfg(windows)]
#[path = "shell_windows.rs"]
mod native;
#[path = "shell_unix.rs"]
mod openssh;
#[cfg(windows)]
pub use native::ShellHandle;
#[cfg(windows)]
pub(super) use native::open;
#[cfg(unix)]
pub use openssh::ShellHandle;
#[cfg(unix)]
pub(super) use openssh::open;

fn remote_shell(path: &str) -> crate::Result<String> {
    Ok(format!(
        "cd -- {} && exec \"${{SHELL:-/bin/sh}}\" -l",
        crate::ssh::quote(path)?
    ))
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ShellEvent {
    Output { bytes: Vec<u8> },
    Closed { code: Option<u32> },
}
