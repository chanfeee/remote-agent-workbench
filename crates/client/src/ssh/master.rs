use super::askpass::Askpass;
use super::credentials::Credentials;
use super::*;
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
    let identity = options
        .identity_file
        .as_deref()
        .filter(|_| options.verify_identity_only);
    // OpenSSH can still try IdentityFile entries from config. Keep its local
    // authentication trace separate from proxy and remote stderr.
    let identity_log = identity
        .map(|_| tempfile::NamedTempFile::new())
        .transpose()?;
    if let Some(log) = &identity_log {
        command.args(["-vv", "-E"]).arg(log.path());
    }
    let password_only = options
        .credentials
        .as_ref()
        .is_some_and(Credentials::is_pending);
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
            let mut detail = match master.diagnostic.take() {
                Some(task) => task.await.unwrap_or_default(),
                None => String::new(),
            };
            if askpass.as_ref().is_some_and(Askpass::failed) {
                return Err(ClientError::Credentials);
            }
            if let Some(log) = &identity_log
                && let Ok(bytes) = std::fs::read(log.path())
            {
                detail.push_str(&String::from_utf8_lossy(&bytes));
            }
            let error = classify(status.code().unwrap_or(255), &detail);
            let saved_password_used = askpass.as_ref().is_some_and(Askpass::saved_password_used);
            return Err(map_auth_error(error, saved_password_used));
        }
        if socket.try_exists()? {
            let verified_key = if let Some((identity, log)) = identity.zip(identity_log.as_ref()) {
                let detail = std::fs::read(log.path())?;
                Some(candidate_key_used(
                    &String::from_utf8_lossy(&detail),
                    identity,
                ))
            } else {
                None
            };
            if let Err(error) = verify_candidate_auth(
                password_only,
                askpass.as_ref().is_some_and(Askpass::saved_password_used),
                verified_key,
            ) {
                master.stop().await?;
                return Err(error);
            }
            visible.store(false, Ordering::Release);
            return Ok(master);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(ClientError::Timeout);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn verify_candidate_auth(
    password_only: bool,
    saved_password_used: bool,
    verified_key: Option<bool>,
) -> Result<()> {
    let message = if password_only && !saved_password_used {
        "SSH server did not authenticate the candidate password"
    } else if verified_key == Some(false) {
        "SSH server did not authenticate the candidate private key"
    } else {
        return Ok(());
    };
    Err(Fault::new("SSH_AUTH_REQUIRED", message).into())
}

fn candidate_key_used(detail: &str, identity: &Path) -> bool {
    let identity = identity.to_string_lossy();
    let mut candidate = false;
    let mut candidate_partial = false;
    for line in detail.lines() {
        if let Some(path) = line.strip_prefix("debug1: Trying private key: ") {
            candidate = path == identity;
        } else if line.starts_with("debug1: Offering public key: ")
            || line.starts_with("debug1: Next authentication method: ")
        {
            candidate = false;
        } else if let Some(accepted) = line.strip_prefix("debug1: Server accepts key: ") {
            // The key type and fingerprint follow the path, which may contain spaces.
            candidate = accepted
                .rsplit_once(" SHA256:")
                .and_then(|(path_and_type, _)| path_and_type.rsplit_once(' '))
                .is_some_and(|(path, _)| path == identity);
        } else if let Some(signer) = line
            .strip_prefix("debug2: sign_and_send_pubkey: using private key \"")
            .and_then(|signer| signer.strip_suffix("\" for certificate"))
        {
            candidate = signer == identity;
        } else if matches!(
            line.strip_prefix("debug1: ").unwrap_or(line),
            "Authenticated with partial success."
                | "Authenticated using \"publickey\" with partial success."
        ) {
            candidate_partial |= candidate;
        } else if line.starts_with("Authenticated to ") && line.ends_with(" using \"publickey\".")
            || line == "debug1: Authentication succeeded (publickey)."
        {
            return candidate || candidate_partial;
        } else if line.starts_with("Authenticated to ")
            && line.ends_with(" using \"keyboard-interactive\".")
            || line == "debug1: Authentication succeeded (keyboard-interactive)."
        {
            return candidate_partial;
        }
    }
    false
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

    #[test]
    fn password_verification_requires_candidate_delivery() {
        assert!(matches!(
            verify_candidate_auth(true, false, None),
            Err(error) if error.code() == "SSH_AUTH_REQUIRED"
        ));
        assert!(verify_candidate_auth(true, true, None).is_ok());
        assert!(verify_candidate_auth(false, false, None).is_ok());
    }

    #[test]
    fn key_verification_requires_success_with_the_selected_file() {
        let selected = Path::new("/keys/selected key");
        let candidate =
            "debug1: Server accepts key: /keys/selected key ED25519 SHA256:fixture explicit\n";
        let other =
            "debug1: Offering public key: /keys/selected key other ED25519 SHA256:other explicit\n";
        let signed_certificate = "debug2: sign_and_send_pubkey: using private key \"/keys/selected key\" for certificate\n";
        let accepted = "Authenticated to fixture.invalid using \"publickey\".";
        assert!(candidate_key_used(
            &format!("{candidate}{accepted}"),
            selected
        ));
        assert!(!candidate_key_used(
            &format!("{candidate}{other}{accepted}"),
            selected
        ));
        assert!(!candidate_key_used(candidate, selected));
        assert!(candidate_key_used(
            &format!("{other}{signed_certificate}{accepted}"),
            selected
        ));
        assert!(!candidate_key_used(
            "Authenticated to fixture.invalid using \"none\".",
            selected
        ));
    }

    #[test]
    fn key_verification_requires_candidate_proof_before_mfa_finishes() {
        let selected = Path::new("/keys/selected key");
        let candidate = "debug1: Trying private key: /keys/selected key";
        let other = "debug1: Server accepts key: /keys/fallback ED25519 SHA256:other explicit";
        let offered = "debug1: Offering public key: /keys/fallback ED25519 SHA256:other explicit";
        let keyboard = "Authenticated to fixture.invalid using \"keyboard-interactive\".";
        let partial = "Authenticated using \"publickey\" with partial success.";
        let legacy = "Authenticated with partial success.";
        let next = "debug1: Next authentication method: keyboard-interactive";
        for (trace, verified) in [
            (
                format!("{candidate}\n{partial}\n{offered}\n{keyboard}"),
                true,
            ),
            (
                format!(
                    "{candidate}\n{legacy}\ndebug1: Authentication succeeded (keyboard-interactive)."
                ),
                true,
            ),
            (
                format!("{candidate}\n{offered}\n{other}\n{partial}\n{keyboard}"),
                false,
            ),
            (format!("{candidate}\n{next}\n{legacy}\n{keyboard}"), false),
            (keyboard.into(), false),
            (
                format!(
                    "{candidate}\n{offered}\n{other}\ndebug1: Authentication succeeded (publickey)."
                ),
                false,
            ),
        ] {
            assert_eq!(candidate_key_used(&trace, selected), verified, "{trace}");
        }
    }

    #[tokio::test]
    async fn save_identity_verifies_private_only_key_with_mfa() -> Result<()> {
        use crate::application::{Client, ClientOptions};
        let root = tempfile::tempdir()?;
        let program = root.path().join("fake-ssh");
        let key = root.path().join("candidate key");
        assert!(
            tokio::process::Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "fixture", "-f"])
                .arg(&key)
                .status()
                .await?
                .success()
        );
        std::fs::remove_file(key.with_extension("pub"))?;
        let client = Client::open(ClientOptions {
            data_dir: Some(root.path().join("store")),
            ssh_config: Some("/dev/null".into()),
            ..Default::default()
        })
        .await?;
        let endpoint = SshEndpoint::parse("fixture.invalid", None)?;
        let store = crate::store::LocalStore::open(&root.path().join("store")).await?;
        store.save_connection(&endpoint, Some("fixture")).await?;
        store.close().await;
        test_executable(
            &program,
            r#"#!/bin/sh
set -eu
while test "$1" != --; do
    case "$1" in
        -i) candidate=$2; shift ;;
        -E) log=$2; shift ;;
        -S) socket=$2; shift ;;
        PreferredAuthentications=publickey,keyboard-interactive) mfa=1 ;;
        KbdInteractiveAuthentication=no) exit 1 ;;
    esac
    shift
done
test "$mfa" = 1
test -f "$candidate"
test ! -e "$candidate.pub"
printf 'debug1: Trying private key: %s\n' "$candidate" > "$log"
printf '%s\n' 'Authenticated using "publickey" with partial success.' \
    'Authenticated to fixture.invalid using "keyboard-interactive".' >> "$log"
: > "$socket"
exec /bin/sleep 60
"#,
        )?;
        let key = key.canonicalize()?;
        let servers = client.servers();
        TEST_SSH
            .scope(program, servers.save_identity("fixture", Some(key.clone())))
            .await?;
        assert_eq!(servers.authentication("fixture").await?.identity, Some(key));
        client.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn non_tty_master_enables_graphical_askpass_unless_silent() -> Result<()> {
        let endpoint = SshEndpoint::parse("fixture@example.invalid", None)?;
        let handler: interaction::AuthenticationHandler =
            Arc::new(|_| Box::pin(async { Ok(None) }));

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
            (
                "kinit: Kerberos ticket expired",
                "Kerberos credentials expired",
            ),
            (
                "ssh: Could not resolve hostname host.invalid",
                "SSH hostname resolution failed",
            ),
            (
                "ProxyJump host jump.invalid failed",
                "SSH ProxyJump connection failed",
            ),
            ("connect: Connection refused", "SSH connection refused"),
            (
                "ssh: connect: Operation timed out",
                "SSH connection timed out",
            ),
        ] {
            let error = classify(255, detail);
            assert_eq!(error.code(), "SSH_FAILED");
            assert!(error.retryable());
            assert!(error.to_string().contains(expected));
        }
        let sanitized =
            classify(255, "\u{1b}[31mconnection failed\u{1b}[0m password=hunter2").to_string();
        assert!(!sanitized.contains("hunter2"));
        assert!(!sanitized.contains('\u{1b}'));
    }
}
