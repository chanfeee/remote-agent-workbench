use super::*;

#[test]
fn password_verification_requires_candidate_delivery() {
    assert!(matches!(
        verify_candidate_password(true, false),
        Err(error) if error.code() == "SSH_AUTH_REQUIRED"
    ));
    assert!(verify_candidate_password(true, true).is_ok());
    assert!(verify_candidate_password(false, false).is_ok());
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
        -G) printf '%s\n' 'hostname target.fixture.invalid' 'user fixture' 'port 2222'; exit 0 ;;
        -S) socket=$2; shift ;;
        Hostname=*|-l|-i|-p) exit 1 ;;
    esac
    shift
done
test "$2" = fixture.invalid
test "$SSH_ASKPASS_REQUIRE" = force
"$SSH_ASKPASS" "fixture@target.fixture.invalid's password: " > "$0.answer"
IFS= read -r answer < "$0.answer"
test "$answer" = fixture-answer
: > "$socket"
exec /bin/sleep 60
"#,
    )?;
    let directory = root.path().join("store");
    let endpoint = SshEndpoint::parse("fixture.invalid", None)?;
    let ssh_config = Some("/dev/null".into());
    let store = LocalStore::open(&directory).await?;
    let record = store.save_connection(&endpoint, Some("fixture")).await?;
    // Use an old port so the CLI proves it still checks the row's binding before vault access.
    let target = crate::ssh::target::Target {
        hostname: "target.fixture.invalid".into(),
        user: "fixture".into(),
        port: 2223,
    }
    .binding()?;
    let reference = SecretRef::new("missing-legacy-password")?;
    store
        .reserve_ssh_credential(&record.id, &reference, &target)
        .await?;
    store
        .activate_ssh_credential(&record.id, None, &reference)
        .await?;
    store.close().await;

    let client = Client::open(ClientOptions {
        data_dir: Some(directory.clone()),
        ssh_config: ssh_config.clone(),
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
    let opened = TEST_SSH
        .scope(
            program.clone(),
            client.workspaces().open("fixture", "/fixture"),
        )
        .await;
    assert!(matches!(
        opened,
        Err(ClientError::Argument(
            "service bundle missing; use a packaged remote-codex distribution"
        ))
    ));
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

    let cli = Client::open(ClientOptions {
        data_dir: Some(directory),
        ssh_config,
        ..Default::default()
    })
    .await?;
    let opened = TEST_SSH
        .scope(program, cli.workspaces().open("fixture", "/fixture"))
        .await;
    assert!(matches!(opened, Err(error) if error.code() == "SSH_CREDENTIAL_TARGET_CHANGED"));
    cli.close().await;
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
