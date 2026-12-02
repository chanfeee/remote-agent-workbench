use super::ConnectOptions;
use crate::connection::SshEndpoint;
use std::path::Path;
use tokio::process::Command;

pub(super) fn command(
    program: &Path,
    options: &ConnectOptions,
    endpoint: &SshEndpoint,
    profile: Option<&Path>,
    batch: bool,
) -> Command {
    let mut command = tokio::process::Command::new(program);
    command.args([
        "-T",
        "-o",
        "ConnectTimeout=15",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=4",
        "-o",
        "StrictHostKeyChecking=ask",
        "-o",
        "ForwardAgent=no",
    ]);
    let profile_ssh = profile.map(|home| home.join(".ssh"));
    let config = options
        .config
        .clone()
        .or_else(|| profile_ssh.as_ref().map(|ssh| ssh.join("config")));
    if let Some(config) = config {
        command.arg("-F").arg(config);
    }
    if let Some(ssh) = profile_ssh {
        command
            .args([
                "-o",
                "GlobalKnownHostsFile=none",
                "-o",
                "IdentityAgent=none",
                "-o",
                "IdentityFile=none",
                "-o",
                "AddKeysToAgent=no",
            ])
            .arg("-o")
            .arg(format!(
                "UserKnownHostsFile={}",
                ssh.join("known_hosts").display()
            ));
    }
    if batch {
        command.args(["-o", "BatchMode=yes"]);
    }
    if let Some(port) = endpoint.port() {
        command.arg("-p").arg(port.to_string());
    }
    if let Some(user) = endpoint.user() {
        command.arg("-l").arg(user);
    }
    command
}

#[cfg(any(windows, test))]
pub(super) fn installed_windows_client(
    system_root: Option<&Path>,
) -> crate::Result<std::path::PathBuf> {
    if let Some(root) = system_root.filter(|root| root.is_absolute()) {
        let program = root.join("System32/OpenSSH/ssh.exe");
        if program.is_file() {
            return Ok(program);
        }
    }
    Err(remote_codex_protocol::Fault::new(
        "SSH_OPENSSH_UNAVAILABLE",
        "Windows OpenSSH (ssh.exe) is unavailable. Install the Windows OpenSSH Client optional feature or select native Windows SSH.",
    )
    .into())
}

#[cfg(any(windows, test))]
pub(super) fn windows_base_command(
    program: &Path,
    options: &ConnectOptions,
    endpoint: &SshEndpoint,
    profile: Option<&Path>,
) -> Command {
    let mut command = command(program, options, endpoint, profile, true);
    command
        .args(["-o", "ClearAllForwardings=yes"])
        .env("LC_ALL", "C")
        .kill_on_drop(true);
    // CREATE_NO_WINDOW keeps non-PTY subprocesses out of the Desktop UI.
    #[cfg(windows)]
    remote_codex_platform::process::hide_console(command.as_std_mut());
    command
}

#[cfg(any(windows, test))]
pub(super) fn windows_command(
    program: &Path,
    options: &ConnectOptions,
    endpoint: &SshEndpoint,
    profile: Option<&Path>,
    remote: &str,
    terminal: bool,
) -> Command {
    let mut command = windows_base_command(program, options, endpoint, profile);
    if terminal {
        command.arg("-tt");
    }
    command.arg("--").arg(endpoint.host()).arg(remote);
    command
}

#[cfg(any(windows, test))]
pub(super) fn unsupported_windows_directive(name: &str) -> crate::ClientError {
    remote_codex_protocol::Fault::new(
        "SSH_CONFIG_UNSUPPORTED",
        &format!(
            "Windows native SSH does not support the '{name}' directive. Set ssh.windows_transport=openssh to use Windows OpenSSH (ssh.exe), or use a basic Host configuration."
        ),
    )
    .into()
}

/// Wait for the remote shell marker before passing the pipes to a protocol
/// caller. SSH authentication failures otherwise look like an empty response.
#[cfg(any(windows, all(test, unix)))]
pub(super) async fn open_channel(mut command: Command) -> crate::Result<super::SshProcess> {
    use crate::ClientError;
    use std::{io::Cursor, process::Stdio, time::Duration};
    use tokio::io::AsyncReadExt;

    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.as_mut().ok_or(ClientError::RemoteResponse)?;
    let stderr = child.stderr.as_mut().ok_or(ClientError::RemoteResponse)?;
    let mut marker = [0; 1];
    let mut buffer = [0; 1024];
    let mut diagnostic = Vec::new();
    let opened = tokio::time::timeout(Duration::from_secs(20), async {
        let mut stderr_open = true;
        loop {
            tokio::select! {
                count = stdout.read(&mut marker) => break count,
                count = stderr.read(&mut buffer), if stderr_open => {
                    let count = count?;
                    stderr_open = count != 0;
                    diagnostic.extend_from_slice(&buffer[..count]);
                    if diagnostic.len() > 8192 {
                        diagnostic.drain(..diagnostic.len() - 8192);
                    }
                }
            }
        }
    })
    .await
    .map_err(|_| ClientError::Timeout)??;
    if opened == 0 {
        diagnostic.extend(
            tokio::time::timeout(Duration::from_secs(5), super::capture::bounded(stderr))
                .await
                .map_err(|_| ClientError::Timeout)??,
        );
        let detail = String::from_utf8_lossy(&diagnostic);
        let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .map_err(|_| ClientError::Timeout)??;
        return Err(super::diagnostics::connection_error(
            status.code().unwrap_or(255),
            &detail,
        ));
    }
    if marker != [0] {
        return Err(ClientError::RemoteResponse);
    }
    let mut process = super::SshProcess::from_child(child)?;
    let stderr = process.stderr.take().ok_or(ClientError::RemoteResponse)?;
    process.stderr = Some(Box::pin(Cursor::new(diagnostic).chain(stderr)));
    Ok(process)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Result,
        config::{self, ConfigInput, ConfigLayer},
    };

    #[test]
    fn windows_ssh_transport_is_explicit_and_has_no_auto_mode() -> Result<()> {
        let mut layer = ConfigLayer::new();
        assert!(!config::resolve(&layer)?.windows_openssh());
        assert!(
            layer
                .set("ssh.windows_transport", ConfigInput::Plain("auto"))
                .is_err()
        );
        layer.set("ssh.windows_transport", ConfigInput::Plain("openssh"))?;
        assert!(config::resolve(&layer)?.windows_openssh());
        layer.set("ssh.windows_transport", ConfigInput::Plain("native"))?;
        assert!(!config::resolve(&layer)?.windows_openssh());
        Ok(())
    }

    #[test]
    fn windows_ssh_does_not_fall_back_when_the_optional_client_is_missing() -> Result<()> {
        let root = tempfile::tempdir()?;
        for system_root in [None, Some(Path::new("relative")), Some(root.path())] {
            assert!(
                installed_windows_client(system_root)
                    .is_err_and(|error| error.code() == "SSH_OPENSSH_UNAVAILABLE")
            );
        }
        let executable = root.path().join("System32/OpenSSH/ssh.exe");
        std::fs::create_dir_all(root.path().join("System32/OpenSSH"))?;
        std::fs::write(&executable, [])?;
        assert_eq!(installed_windows_client(Some(root.path()))?, executable);
        Ok(())
    }

    #[test]
    fn windows_ssh_arguments_preserve_alias_overrides_and_local_credentials() -> Result<()> {
        use std::ffi::OsStr;
        let endpoint = SshEndpoint::parse("alice@fixture", Some(2222))?;
        let config = Path::new("profile with spaces/ssh_config");
        let options = ConnectOptions {
            config: Some(config.into()),
            ..Default::default()
        };
        let program = Path::new("ssh.exe");
        let command = windows_command(
            program,
            &options,
            &endpoint,
            None,
            "echo 'two words'",
            false,
        );
        let command = command.as_std();
        assert_eq!(command.get_program(), program.as_os_str());
        let args: Vec<_> = command.get_args().collect();
        for pair in [
            [OsStr::new("-F"), config.as_os_str()],
            ["-p".as_ref(), "2222".as_ref()],
            ["-l".as_ref(), "alice".as_ref()],
            ["-o".as_ref(), "BatchMode=yes".as_ref()],
        ] {
            assert!(args.windows(2).any(|window| window == pair));
        }
        assert!(args.ends_with(&[
            "--".as_ref(),
            "fixture".as_ref(),
            "echo 'two words'".as_ref()
        ]));
        assert!(args.iter().all(|arg| {
            let arg = arg.to_string_lossy();
            !matches!(arg.as_ref(), "-M" | "-S" | "-tt" | "-K")
                && !["Control", "GSSAPI", "Identity", "PreferredAuthentications"]
                    .iter()
                    .any(|prefix| arg.starts_with(prefix))
        }));
        assert!(
            command
                .get_envs()
                .all(|(name, _)| name != "SSH_AUTH_SOCK" && name != "KRB5CCNAME")
        );

        let alias = SshEndpoint::parse("fixture", None)?;
        let options = ConnectOptions::default();
        let terminal = windows_command(program, &options, &alias, None, "sh", true);
        let args: Vec<_> = terminal.as_std().get_args().collect();
        assert!(args.ends_with(&[
            "-tt".as_ref(),
            "--".as_ref(),
            "fixture".as_ref(),
            "sh".as_ref()
        ]));
        assert!(
            args.iter()
                .all(|arg| !matches!(arg.to_str(), Some("-F" | "-p" | "-l")))
        );
        let query = super::super::target::config_query(
            windows_base_command(program, &options, &alias, None),
            &alias,
        );
        let args: Vec<_> = query.as_std().get_args().collect();
        assert!(args.ends_with(&["-G".as_ref(), "--".as_ref(), "fixture".as_ref()]));
        Ok(())
    }

    #[test]
    fn windows_ssh_unsupported_directive_explains_the_opt_in() {
        for directive in [
            "include",
            "match",
            "proxyjump",
            "identityagent",
            "gssapiauthentication",
        ] {
            let fault = unsupported_windows_directive(directive).into_fault();
            assert_eq!(fault.code, "SSH_CONFIG_UNSUPPORTED");
            assert!(fault.message.contains(&format!("'{directive}'")));
            assert!(fault.message.contains("ssh.windows_transport=openssh"));
            assert!(fault.message.contains("ssh.exe"));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn direct_ssh_channel_distinguishes_auth_failure_from_remote_output() -> Result<()> {
        use tokio::io::AsyncReadExt;
        let mut failed = Command::new("/bin/sh");
        failed
            .args([
                "-c",
                "printf 'Permission denied (gssapi-with-mic).\\n' >&2; exit 255",
            ])
            .kill_on_drop(true);
        assert!(
            open_channel(failed)
                .await
                .is_err_and(|error| error.code() == "SSH_AUTH_REQUIRED")
        );

        let mut ready = Command::new("/bin/sh");
        ready
            .args(["-c", "printf 'warning' >&2; printf '\\000output'"])
            .kill_on_drop(true);
        let mut process = open_channel(ready).await?;
        let mut stdout = String::new();
        let mut stderr = String::new();
        process
            .stdout
            .take()
            .ok_or(crate::ClientError::RemoteResponse)?
            .read_to_string(&mut stdout)
            .await?;
        process
            .stderr
            .take()
            .ok_or(crate::ClientError::RemoteResponse)?
            .read_to_string(&mut stderr)
            .await?;
        assert_eq!(stdout, "output");
        assert_eq!(stderr, "warning");
        assert_eq!(process.wait().await?, 0);
        Ok(())
    }
}
