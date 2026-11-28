use super::*;
use super::askpass::Askpass;
use remote_codex_protocol::Fault;
use std::process::Stdio;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::io::AsyncReadExt;

pub(super) struct Master {
    child: tokio::process::Child,
    diagnostic: Option<tokio::task::JoinHandle<String>>,
}

impl Master {
    pub(super) fn alive(&mut self) -> Result<bool> {
        Ok(self.child.try_wait()?.is_none())
    }

    pub(super) async fn close(mut self) -> Result<()> {
        self.stop().await
    }

    pub(super) async fn stop(&mut self) -> Result<()> {
        if self.alive()? {
            self.child.kill().await?;
        }
        Ok(())
    }
}

impl Drop for Master {
    fn drop(&mut self) {
        if let Some(task) = &self.diagnostic {
            task.abort();
        }
    }
}

async fn prepare_command(
    options: &ConnectOptions,
    endpoint: &SshEndpoint,
    interactive: bool,
) -> Result<(tokio::process::Command, Option<Askpass>)> {
    // OpenSSH uses the first BatchMode setting, so let askpass set it first.
    let mut command = base_command(
        &ConnectOptions {
            batch: false,
            ..options.clone()
        },
        endpoint,
    );
    let askpass = Askpass::prepare(options, endpoint, interactive, &mut command).await?;
    if askpass.is_none() && options.batch {
        command.args(["-o", "BatchMode=yes"]);
    }
    Ok((command, askpass))
}

pub(super) async fn start(
    options: &ConnectOptions,
    endpoint: &SshEndpoint,
    socket: &Path,
    interactive: bool,
) -> Result<Master> {
    let (mut command, askpass) = prepare_command(options, endpoint, interactive).await?;
    command
        .env("LC_ALL", "C")
        .args([
            "-M",
            "-N",
            "-o",
            "ControlPersist=no",
            "-o",
            "ForkAfterAuthentication=no",
        ])
        .arg("-S")
        .arg(socket)
        .arg("--")
        .arg(endpoint.host())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command.spawn()?;
    if let Some(askpass) = &askpass {
        askpass.bind(child.id().ok_or(ClientError::RemoteResponse)?)?;
    }
    let visible = Arc::new(AtomicBool::new(interactive));
    let display = visible.clone();
    let diagnostic = child.stderr.take().map(|mut stderr| {
        tokio::spawn(async move {
            let mut bytes = Vec::new();
            let mut buffer = [0; 1024];
            while let Ok(count) = stderr.read(&mut buffer).await {
                if count == 0 {
                    break;
                }
                if display.load(Ordering::Acquire) {
                    let _ = std::io::Write::write_all(&mut std::io::stderr(), &buffer[..count]);
                }
                bytes.extend_from_slice(&buffer[..count]);
                if bytes.len() > 8192 {
                    bytes.drain(..bytes.len() - 8192);
                }
            }
            String::from_utf8_lossy(&bytes).into_owned()
        })
    });
    let mut master = Master { child, diagnostic };
    let deadline = tokio::time::Instant::now()
        + Duration::from_secs(if interactive || options.interaction.is_some() {
            180
        } else {
            20
        });
    loop {
        if let Some(status) = master.child.try_wait()? {
            let detail = match master.diagnostic.take() {
                Some(task) => task.await.unwrap_or_default(),
                None => String::new(),
            };
            if askpass.as_ref().is_some_and(Askpass::failed) {
                return Err(ClientError::Credentials);
            }
            let error = classify(status.code().unwrap_or(255), &detail);
            let saved_password_used = askpass.as_ref().is_some_and(Askpass::saved_password_used);
            return Err(map_auth_error(error, saved_password_used));
        }
        if socket.try_exists()? {
            visible.store(false, Ordering::Release);
            return Ok(master);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(ClientError::Timeout);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn map_auth_error(error: ClientError, saved_password_used: bool) -> ClientError {
    if saved_password_used && error.code() == "SSH_AUTH_REQUIRED" {
        Fault::new("SSH_SAVED_PASSWORD_REJECTED",
            "saved SSH password was rejected; update it with remote-codex server auth -n NAME, then reopen or resume the session").into()
    } else {
        error
    }
}

fn classify(status: i32, detail: &str) -> ClientError {
    if detail.contains("REMOTE HOST IDENTIFICATION HAS CHANGED")
        || detail.contains("Host key verification failed")
    {
        Fault::new(
            "SSH_IDENTITY_REQUIRED",
            "SSH host identity could not be verified; review the saved host key before retrying",
        )
        .into()
    } else if detail.contains("Permission denied")
        || detail.contains("Too many authentication failures")
    {
        Fault::new(
            "SSH_AUTH_REQUIRED",
            "SSH authentication is required to restore this connection",
        )
        .into()
    } else {
        ClientError::RemoteFault(
            "SSH_FAILED".into(),
            super::diagnostics::failure_message(status, detail),
            true,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn non_tty_master_enables_graphical_askpass_unless_silent() -> Result<()> {
        let endpoint = SshEndpoint::parse("fixture@example.invalid", None)?;
        let handler: interaction::AuthenticationHandler = Arc::new(|_| Box::pin(async { Ok(None) }));

        for (interaction, expected_batch_mode) in
            [(Some(handler), "batchmode no"), (None, "batchmode yes")]
        {
            let options = ConnectOptions {
                interaction,
                config: Some("/dev/null".into()),
                batch: true,
                ..Default::default()
            };
            let (mut command, askpass) = prepare_command(&options, &endpoint, false).await?;
            assert_eq!(askpass.is_some(), options.interaction.is_some());

            let output = command.args(["-G", "--", endpoint.host()]).output().await?;
            assert!(output.status.success(), "{:?}", output.stderr);
            assert!(
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .any(|line| line == expected_batch_mode)
            );
        }
        Ok(())
    }

    #[test]
    fn authentication_and_identity_are_not_network_retries() {
        assert_eq!(
            classify(255, "Permission denied (publickey,password).").code(),
            "SSH_AUTH_REQUIRED"
        );
        assert_eq!(
            classify(255, "Host key verification failed.").code(),
            "SSH_IDENTITY_REQUIRED"
        );
        assert_eq!(classify(255, "Connection timed out").code(), "SSH_FAILED");
    }

    #[test]
    fn authentication_failure_only_rejects_a_saved_password_when_used() {
        let denied = || classify(255, "Permission denied (keyboard-interactive,password).");
        assert_eq!(map_auth_error(denied(), false).code(), "SSH_AUTH_REQUIRED");
        assert_eq!(
            map_auth_error(denied(), true).code(),
            "SSH_SAVED_PASSWORD_REJECTED"
        );
        assert_eq!(
            map_auth_error(classify(255, "Host key verification failed."), true).code(),
            "SSH_IDENTITY_REQUIRED"
        );
    }

    #[test]
    fn non_authentication_failures_keep_retryability_and_sanitized_diagnostics() {
        for (detail, expected) in [
            ("kinit: Kerberos ticket expired", "Kerberos credentials expired"),
            ("ssh: Could not resolve hostname host.invalid", "SSH hostname resolution failed"),
            ("ProxyJump host jump.invalid failed", "SSH ProxyJump connection failed"),
            ("connect: Connection refused", "SSH connection refused"),
            ("ssh: connect: Operation timed out", "SSH connection timed out"),
        ] {
            let error = classify(255, detail);
            assert_eq!(error.code(), "SSH_FAILED");
            assert!(error.retryable());
            assert!(error.to_string().contains(expected));
        }
        let sanitized = classify(
            255,
            "\u{1b}[31mconnection failed\u{1b}[0m password=hunter2",
        )
        .to_string();
        assert!(!sanitized.contains("hunter2"));
        assert!(!sanitized.contains('\u{1b}'));
    }
}
