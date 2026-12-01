use super::{Askpass, Target, graphical};
use crate::{
    ClientError, Result,
    config::SecretRef,
    ssh::{
        credentials::Credentials,
        interaction::{AuthenticationHandler, AuthenticationKind, AuthenticationPrompt},
        test_executable,
    },
    store::LocalStore,
};
use std::{
    ffi::OsStr,
    io::ErrorKind,
    os::unix::ffi::OsStrExt,
    process::{Output, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};
use tokio::process::Command;
use zeroize::Zeroizing;

const PASSWORD_PROMPT: &str = "user@host's password: ";
const SAVED_PASSWORD: &str = "synthetic-test-password";

fn target() -> Target {
    Target {
        hostname: "host".into(),
        user: "user".into(),
        port: 22,
    }
}

async fn invoke(askpass: &Askpass, message: impl AsRef<OsStr>, hint: &str) -> Result<Output> {
    let mut command = Command::new(askpass.directory.path().join("askpass"));
    command
        .arg(message)
        .env("SSH_ASKPASS_PROMPT", hint)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    Ok(tokio::time::timeout(Duration::from_secs(10), async {
        // A parallel test's fork may still hold the new script's writer until exec.
        let mut retries_left = 5;
        let child = loop {
            match command.spawn() {
                Err(error) if error.kind() == ErrorKind::ExecutableFileBusy && retries_left > 0 => {
                    retries_left -= 1;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                result => break result?,
            }
        };
        child.wait_with_output().await
    })
    .await
    .map_err(|_| ClientError::Timeout)??)
}

#[tokio::test]
async fn password_is_only_released_for_owned_master_and_exact_target_prompt() -> Result<()> {
    let mut command = Command::new("ssh");
    let askpass = Askpass::password_only(
        &target(),
        Zeroizing::new(SAVED_PASSWORD.into()),
        false,
        &mut command,
    )?;
    assert!(command.as_std().get_args().take(6).eq([
        "-o",
        "Hostname=host",
        "-l",
        "user",
        "-p",
        "22",
    ]));
    askpass.bind(0)?;
    assert!(
        !invoke(&askpass, PASSWORD_PROMPT, "")
            .await?
            .status
            .success(),
        "ProxyJump children must not receive the target password"
    );
    askpass.bind(std::process::id())?;
    for denied in [
        "user@other-host's password: ",
        "another@host's password: ",
        "Enter passphrase for key '/keys/key': ",
        "Verification code: ",
        "Are you sure you want to continue connecting (yes/no/[fingerprint])? ",
        "user@host's password: $(touch /tmp/invalid-askpass-injection)",
    ] {
        let result = invoke(&askpass, denied, "").await?;
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
    }
    assert!(!askpass.saved_password_used());
    let accepted = invoke(&askpass, PASSWORD_PROMPT, "").await?;
    assert!(accepted.status.success());
    assert_eq!(
        accepted.stdout.strip_suffix(b"\n"),
        Some(SAVED_PASSWORD.as_bytes())
    );
    assert!(askpass.saved_password_used());
    Ok(())
}

fn graphical_fixture(
    credential: Option<&Credentials>,
    answer: Option<&'static str>,
    command: &mut Command,
) -> Result<(Askpass, mpsc::Receiver<AuthenticationPrompt>)> {
    let (sender, received) = mpsc::channel();
    let handler: AuthenticationHandler = Arc::new(move |prompt| {
        let sent = sender.send(prompt);
        Box::pin(async move {
            sent.map_err(std::io::Error::other)?;
            Ok(answer.map(|value| Zeroizing::new(value.to_owned())))
        })
    });
    let askpass = graphical::install(
        &target(),
        credential.map(|credentials| (credentials, Zeroizing::new(SAVED_PASSWORD.into()))),
        command,
        handler,
    )?;
    askpass.bind(std::process::id())?;
    Ok((askpass, received))
}

#[tokio::test]
async fn graphical_limits_password_attempts_only_with_credentials() -> Result<()> {
    let root = tempfile::tempdir()?;
    let store = LocalStore::open(&root.path().join("state")).await?;
    for (credentials, pending) in [
        (None, false),
        (Some(Credentials::saved(&store, "fixture")), false),
        (
            Some(Credentials::pending(
                &store,
                "fixture",
                SecretRef::new("fixture-candidate")?,
            )),
            true,
        ),
    ] {
        let mut command = Command::new("ssh");
        let _askpass = graphical_fixture(credentials.as_ref(), None, &mut command)?;
        let args: Vec<_> = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy())
            .collect();
        assert_eq!(
            args.iter().any(|arg| arg == "NumberOfPasswordPrompts=1"),
            credentials.is_some()
        );
        for pair in [["-o", "Hostname=host"], ["-l", "user"], ["-p", "22"]] {
            assert_eq!(
                args.windows(2).any(|window| window == pair),
                credentials.is_some()
            );
        }
        let preferred = args
            .iter()
            .find(|arg| arg.starts_with("PreferredAuthentications="));
        assert_eq!(
            preferred.map(|arg| arg.as_ref()),
            pending.then_some("PreferredAuthentications=password")
        );
        assert_eq!(
            args.iter().any(|arg| arg == "PasswordAuthentication=yes"),
            pending
        );
        if !pending {
            assert!(
                !args
                    .iter()
                    .any(|arg| arg == "KbdInteractiveAuthentication=no")
            );
        }
    }
    store.close().await;
    Ok(())
}

#[tokio::test]
async fn graphical_challenge_reaches_handler_without_releasing_saved_password() -> Result<()> {
    let root = tempfile::tempdir()?;
    let store = LocalStore::open(&root.path().join("state")).await?;
    let credentials = Credentials::saved(&store, "fixture");
    let (askpass, received) = graphical_fixture(
        Some(&credentials),
        Some(" 123456 "),
        &mut Command::new("ssh"),
    )?;
    let challenge = "user@host's password: \nDuo two-factor login\nVerification code: ";
    let response = invoke(&askpass, challenge, "").await?;
    assert!(response.status.success());
    assert_eq!(response.stdout, b" 123456 \n");
    let prompt = received.try_recv().map_err(std::io::Error::other)?;
    assert!(matches!(prompt.kind, AuthenticationKind::Challenge));
    assert_eq!(prompt.target, target().binding()?);
    assert_eq!(prompt.message, challenge);
    assert!(!askpass.saved_password_used());

    let response = invoke(&askpass, PASSWORD_PROMPT, "").await?;
    assert!(response.status.success());
    assert_eq!(
        response.stdout.strip_suffix(b"\n"),
        Some(SAVED_PASSWORD.as_bytes())
    );
    assert!(askpass.saved_password_used());
    assert!(matches!(
        received.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    store.close().await;
    Ok(())
}

#[tokio::test]
async fn graphical_empty_answer_is_accepted_and_cancellation_fails() -> Result<()> {
    for answer in [Some(""), None] {
        let (askpass, received) = graphical_fixture(None, answer, &mut Command::new("ssh"))?;
        let response = invoke(&askpass, "Press Enter to continue: ", "").await?;
        assert_eq!(response.status.success(), answer.is_some());
        assert_eq!(
            response.stdout,
            if answer.is_some() { &b"\n"[..] } else { b"" }
        );
        let prompt = received.try_recv().map_err(std::io::Error::other)?;
        assert!(matches!(prompt.kind, AuthenticationKind::Challenge));
        assert!(!askpass.saved_password_used());
        if answer.is_none() {
            let second = tokio::time::timeout(
                Duration::from_secs(2),
                invoke(&askpass, PASSWORD_PROMPT, ""),
            )
            .await
            .map_err(|_| ClientError::Timeout)??;
            assert!(!second.status.success());
            assert!(second.stdout.is_empty());
            assert!(received.try_recv().is_err());
        }
    }
    Ok(())
}

#[tokio::test]
async fn graphical_decodes_non_utf8_prompts_lossily() -> Result<()> {
    let (askpass, received) =
        graphical_fixture(None, Some("fixture-answer"), &mut Command::new("ssh"))?;
    let message = OsStr::from_bytes(b"Fixture\xff verification code: ");
    let response = invoke(&askpass, message, "").await?;
    assert!(response.status.success());
    assert_eq!(response.stdout, b"fixture-answer\n");
    let prompt = received.try_recv().map_err(std::io::Error::other)?;
    assert_eq!(prompt.message, "Fixture\u{fffd} verification code: ");
    assert!(matches!(prompt.kind, AuthenticationKind::Challenge));
    Ok(())
}

#[tokio::test]
async fn graphical_ssh_retries_a_rejected_password_and_stops_on_cancel() -> Result<()> {
    let root = tempfile::tempdir()?;
    let program = root.path().join("fake-ssh");
    test_executable(
        &program,
        r#"#!/bin/sh
set -eu
limit=3
for option in "$@"; do
    case "$option" in
        NumberOfPasswordPrompts=*) limit=${option#*=} ;;
    esac
done
attempt=1
while test "$attempt" -le "$limit"; do
    printf '%s\n' "$attempt"
    "$SSH_ASKPASS" "$RC_TEST_PROMPT" > "$RC_TEST_ANSWER" || exit 13
    IFS= read -r answer < "$RC_TEST_ANSWER"
    if test "$answer" = fixture-correct; then
        exit 0
    fi
    attempt=$((attempt + 1))
done
exit 255
"#,
    )?;

    for first_answer in [Some("fixture-typo"), None] {
        let calls = Arc::new(AtomicUsize::new(0));
        let prompts = calls.clone();
        let handler: AuthenticationHandler = Arc::new(move |prompt| {
            assert!(matches!(prompt.kind, AuthenticationKind::Password));
            let attempt = prompts.fetch_add(1, Ordering::Relaxed);
            let answer = if attempt == 0 {
                first_answer
            } else {
                Some("fixture-correct")
            };
            Box::pin(async move { Ok(answer.map(|value| Zeroizing::new(value.to_owned()))) })
        });
        let mut command = Command::new(&program);
        let askpass = graphical::install(&target(), None, &mut command, handler)?;
        let child = command
            .env("RC_TEST_PROMPT", PASSWORD_PROMPT)
            .env("RC_TEST_ANSWER", root.path().join("reply"))
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        askpass.bind(child.id().ok_or(ClientError::RemoteResponse)?)?;
        let output = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
            .await
            .map_err(|_| ClientError::Timeout)??;
        if first_answer.is_some() {
            assert_eq!(output.status.code(), Some(0));
            assert_eq!(output.stdout, b"1\n2\n");
            assert_eq!(calls.load(Ordering::Relaxed), 2);
        } else {
            assert_eq!(output.status.code(), Some(13));
            assert_eq!(output.stdout, b"1\n");
            assert_eq!(calls.load(Ordering::Relaxed), 1);
        }
    }
    Ok(())
}

#[tokio::test]
async fn graphical_display_only_notice_does_not_invoke_handler() -> Result<()> {
    let root = tempfile::tempdir()?;
    let store = LocalStore::open(&root.path().join("state")).await?;
    let credentials = Credentials::saved(&store, "fixture");
    let (askpass, received) = graphical_fixture(
        Some(&credentials),
        Some("unexpected"),
        &mut Command::new("ssh"),
    )?;
    let response = invoke(&askpass, "Duo Push sent", "none").await?;
    assert!(response.status.success());
    assert!(response.stdout.is_empty());
    assert!(matches!(
        received.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    assert!(!askpass.saved_password_used());
    store.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires access to the native macOS Keychain"]
async fn native_keychain_password_reaches_askpass_without_a_plaintext_file() -> Result<()> {
    use crate::{
        connection::SshEndpoint,
        credentials::{CredentialVault, NativeVault},
        ssh::ConnectOptions,
    };
    let root = tempfile::tempdir()?;
    let store = LocalStore::open(&root.path().join("state")).await?;
    let endpoint = SshEndpoint::parse("fixture@example.invalid", None)?;
    let record = store.save_connection(&endpoint, Some("fixture")).await?;
    let reference = SecretRef::new(&uuid::Uuid::new_v4().to_string())?;
    let vault = NativeVault::new(&store.installation_id().await?);
    let password = zeroize::Zeroizing::new(format!("test-{}", uuid::Uuid::new_v4()));
    vault
        .put(
            &reference,
            &password,
            crate::credentials::locking::write(&store.directory).await?,
        )
        .await?;
    let result = async {
        let options = ConnectOptions {
            credentials: Some(Credentials::pending(&store, &record.id, reference.clone())),
            ..Default::default()
        };
        let target = crate::ssh::target::Target::resolve(&options, &endpoint)
            .await?
            .binding()?;
        store
            .reserve_ssh_credential(&record.id, &reference, &target)
            .await?;
        let mut command = tokio::process::Command::new("ssh");
        let askpass = super::Askpass::prepare(&options, &endpoint, false, &mut command)
            .await?
            .ok_or(crate::ClientError::Credentials)?;
        askpass.bind(std::process::id())?;
        let path = askpass.directory.path().join("askpass");
        assert!(!std::fs::read_to_string(&path)?.contains(password.as_str()));
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            tokio::process::Command::new(&path)
                .arg("fixture@example.invalid's password: ")
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| crate::ClientError::Timeout)??;
        if !output.status.success()
            || output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout) != password.as_bytes()
        {
            return Err(crate::ClientError::Credentials);
        }
        Ok(())
    }
    .await;
    let cleanup = vault.delete(&reference).await;
    store.close().await;
    cleanup?;
    result
}
