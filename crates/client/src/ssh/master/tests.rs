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
    let signed_certificate =
        "debug2: sign_and_send_pubkey: using private key \"/keys/selected key\" for certificate\n";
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
async fn disabled_saved_passwords_use_interactive_authentication() -> Result<()> {
    use crate::{
        application::{Client, ClientOptions},
        config::SecretRef,
        ssh::interaction::AuthenticationKind,
        store::LocalStore,
    };
    use zeroize::Zeroizing;

    let root = tempfile::tempdir()?;
    let program = root.path().join("fake-ssh");
    test_executable(
        &program,
        r#"#!/bin/sh
set -eu
while test "$1" != --; do
    case "$1" in
        -G) printf '%s\n' 'hostname fixture.invalid' 'user fixture' 'port 22'; exit 0 ;;
        -S) socket=$2; shift ;;
    esac
    shift
done
"$SSH_ASKPASS" "fixture@fixture.invalid's password: " > "$0.answer"
IFS= read -r answer < "$0.answer"
test "$answer" = fixture-answer
: > "$socket"
exec /bin/sleep 60
"#,
    )?;
    let directory = root.path().join("store");
    let endpoint = SshEndpoint::parse("fixture@fixture.invalid", None)?;
    let ssh_config = Some("/dev/null".into());
    let options = ConnectOptions {
        config: ssh_config.clone(),
        ..Default::default()
    };
    let target = TEST_SSH
        .scope(
            program.clone(),
            crate::ssh::target::Target::resolve(&options, &endpoint),
        )
        .await?
        .binding()?;
    let store = LocalStore::open(&directory).await?;
    let record = store.save_connection(&endpoint, Some("fixture")).await?;
    // There is no matching vault item, so trying to resolve this row fails before SSH.
    let reference = SecretRef::new("missing-legacy-password")?;
    store
        .reserve_ssh_credential(&record.id, &reference, &target)
        .await?;
    store
        .activate_ssh_credential(&record.id, None, &reference)
        .await?;
    store.close().await;

    let client = Client::open(ClientOptions {
        data_dir: Some(directory),
        ssh_config,
        authentication: Some(Arc::new(|prompt| {
            assert!(matches!(prompt.kind, AuthenticationKind::Password));
            Box::pin(async { Ok(Some(Zeroizing::new("fixture-answer".into()))) })
        })),
        disable_saved_ssh_passwords: true,
        ..Default::default()
    })
    .await?;
    let servers = client.servers();
    assert!(servers.authentication("fixture").await?.password_saved);
    TEST_SSH
        .scope(program, servers.save_identity("fixture", None))
        .await?;
    assert!(matches!(
        servers
            .save_password("fixture", Zeroizing::new("fixture-answer".into()))
            .await,
        Err(ClientError::Unsupported(
            "saving SSH passwords is disabled in this client"
        ))
    ));
    assert!(servers.authentication("fixture").await?.password_saved);
    client.close().await;
    Ok(())
}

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
fn authentication_failure_retains_only_sanitized_auth_diagnostics() {
    for (detail, expected) in [
        (
            "fixture banner\r\n\x1b[31mfixture@example.invalid: Permis\x1b[0msion denied (publickey,password). password=fixture-secret",
            "fixture@example.invalid: Permission denied (publickey,password). password=<redacted>",
        ),
        (
            "\x1b[1mReceived disconnect: Too many authentication failures\x1b[0m\nDisconnected from fixture.invalid",
            "Received disconnect: Too many authentication failures",
        ),
        (
            "Authentication failed.\nAuthentication failed.\nPermission denied, please try again.",
            "Authentication failed. Permission denied, please try again.",
        ),
    ] {
        let error = classify(255, detail);
        assert_eq!(error.code(), "SSH_AUTH_REQUIRED");
        assert_eq!(
            error.into_fault().message,
            format!("SSH authentication is required to restore this connection ({expected})")
        );
    }
}

#[test]
fn authentication_failure_only_rejects_a_saved_password_when_used() {
    let denied = || classify(255, "Permission denied (keyboard-interactive,password).");
    assert_eq!(map_auth_error(denied(), false).code(), "SSH_AUTH_REQUIRED");
    let rejected = map_auth_error(denied(), true).into_fault();
    assert_eq!(rejected.code, "SSH_SAVED_PASSWORD_REJECTED");
    assert!(
        rejected
            .message
            .starts_with("saved SSH password was rejected")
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
