use super::*;
use crate::{config::ConfigInput, connection::SshEndpoint};
use remote_codex_protocol::Fault;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

async fn fixture() -> std::result::Result<(tempfile::TempDir, Recovery), Box<dyn std::error::Error>>
{
    let root = tempfile::tempdir()?;
    let store = LocalStore::open(&root.path().join("state")).await?;
    let server = store
        .save_connection(&SshEndpoint::parse("example.invalid", None)?, Some("dev"))
        .await?;
    let recovery = Recovery::new(store, server.id);
    recovery.attempts().await?;
    Ok((root, recovery))
}

#[tokio::test]
async fn fixed_interval_and_budget_span_transport_and_native_recovery() -> TestResult {
    let (_root, recovery) = fixture().await?;
    tokio::time::pause();
    for attempt in 1..=10 {
        let error = match attempt {
            1 => ClientError::Ssh(255),
            4 => Fault {
                code: "SSH_FAILED".into(),
                message: "SSH channel closed".into(),
                outcome_unknown: true,
            }
            .into(),
            2 => {
                recovery.begin_rebuild()?;
                // Bridge completion crosses the Fault boundary before rebuilding.
                ClientError::RemoteResponse.into_fault().into()
            }
            3 | 5 | 7 | 9 => Fault::new(
                "RECOVERY_SETTINGS_UNCONFIRMED",
                "native settings do not match the recovery snapshot",
            )
            .into(),
            _ => Fault {
                code: "CODEX_RESPONSE_TIMEOUT".into(),
                message: "thread/resume timed out".into(),
                outcome_unknown: true,
            }
            .into(),
        };
        let started = tokio::time::Instant::now();
        tokio::time::timeout(Duration::from_secs(6), recovery.wait(&error))
            .await
            .map_err(|_| "automatic recovery waited for manual intervention")??;
        assert!(
            (Duration::from_secs(5)..=Duration::from_millis(5001)).contains(&started.elapsed())
        );
        assert_eq!(
            *recovery.state.borrow(),
            EnvironmentState::Reconnecting {
                attempt,
                max_attempts: 10,
                retry_in_ms: 0
            }
        );
    }
    assert!(
        tokio::time::timeout(
            Duration::from_secs(60),
            recovery.wait(&ClientError::Ssh(255))
        )
        .await
        .is_err()
    );
    assert!(
        matches!(&*recovery.state.borrow(), EnvironmentState::ActionRequired { code, message } if code == "RECOVERY_RETRIES_EXHAUSTED" && message.contains("10 attempts"))
    );
    assert_eq!(recovery.attempts().await?, (10, 10));
    tokio::time::resume();

    // CLI and App changes take effect on the next episode, including explicit Retry.
    let before = recovery.store.config_snapshot(&recovery.server).await?;
    recovery
        .store
        .set_config(
            &recovery.server,
            "reconnect.max_attempts",
            ConfigInput::Plain("2"),
            before.revision,
        )
        .await?;
    assert_eq!(recovery.attempts().await?, (10, 10));
    {
        let waiting = recovery.wait(&ClientError::Ssh(255));
        tokio::pin!(waiting);
        assert!(futures_util::poll!(&mut waiting).is_pending());
        recovery.retry();
        waiting.await?;
    }
    assert_eq!(recovery.attempts().await?, (1, 2));
    recovery.publish(EnvironmentState::Ready);
    assert!(!recovery.rebuilding());
    assert_eq!(recovery.attempts().await?, (0, 2));
    recovery.store.close().await;
    Ok(())
}

#[tokio::test]
async fn cancellation_and_unsafe_errors_do_not_start_attempts() -> TestResult {
    let (_root, recovery) = fixture().await?;
    tokio::time::pause();
    assert!(
        tokio::time::timeout(
            Duration::from_secs(2),
            recovery.wait(&ClientError::Ssh(255))
        )
        .await
        .is_err()
    );
    assert_eq!(recovery.attempts().await?, (0, 10));
    recovery.begin_rebuild()?;
    for fault in [
        Fault::unknown("turn/start outcome unknown"),
        Fault::new("SSH_AUTH_REQUIRED", "authentication required"),
        Fault::new("REMOTE_IDENTITY_CHANGED", "identity changed"),
        Fault::new("SKILLS_CHANGED", "skills changed"),
    ] {
        let code = fault.code.clone();
        assert!(
            tokio::time::timeout(Duration::from_secs(60), recovery.wait(&fault.into()))
                .await
                .is_err()
        );
        assert!(
            matches!(&*recovery.state.borrow(), EnvironmentState::ActionRequired { code: actual, .. } if actual == &code)
        );
        assert_eq!(recovery.attempts().await?, (0, 10));
    }
    tokio::time::resume();
    recovery.store.close().await;
    Ok(())
}

#[tokio::test]
async fn retry_clicks_only_wake_the_current_wait() -> TestResult {
    let (_root, recovery) = fixture().await?;
    tokio::time::pause();
    // A delayed click after recovery must not skip the next outage's delay.
    recovery.retry();
    let started = tokio::time::Instant::now();
    recovery.wait(&ClientError::Ssh(255)).await?;
    assert!(started.elapsed() >= Duration::from_secs(5));
    tokio::time::resume();

    // Repeated clicks wake one wait, without leaving another reset queued.
    {
        let waiting = recovery.wait(&ClientError::Ssh(255));
        tokio::pin!(waiting);
        assert!(futures_util::poll!(&mut waiting).is_pending());
        recovery.retry();
        recovery.retry();
        waiting.await?;
    }
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    recovery.wait(&ClientError::Ssh(255)).await?;
    assert!(started.elapsed() >= Duration::from_secs(5));
    assert_eq!(recovery.attempts().await?, (2, 10));
    tokio::time::resume();
    recovery.store.close().await;
    Ok(())
}

#[tokio::test]
async fn exhausted_transport_returns_to_owner_before_waiting_for_a_new_message() -> TestResult {
    let (_root, recovery) = fixture().await?;
    tokio::time::pause();
    for _ in 0..10 {
        recovery.wait(&ClientError::Ssh(255)).await?;
    }
    let error = recovery
        .wait(&ClientError::Ssh(255))
        .await
        .err()
        .ok_or("transport stayed open")?;
    assert_eq!(error.code(), "RECOVERY_RETRIES_EXHAUSTED");
    assert!(!matches!(
        *recovery.state.borrow(),
        EnvironmentState::ActionRequired { .. }
    ));
    recovery.begin_rebuild()?;
    tokio::time::resume();
    {
        let waiting = recovery.wait(&error);
        tokio::pin!(waiting);
        assert!(futures_util::poll!(&mut waiting).is_pending());
        assert!(
            matches!(&*recovery.state.borrow(), EnvironmentState::ActionRequired { code, message } if code == "RECOVERY_RETRIES_EXHAUSTED" && message.starts_with("Connection failed after 10 attempts."))
        );
        recovery.retry();
        waiting.await?;
    }
    assert_eq!(recovery.attempts().await?, (1, 10));
    recovery.store.close().await;
    Ok(())
}

#[tokio::test]
async fn manual_pause_is_session_scoped_and_stale_ack_cannot_resume_a_later_pause() -> TestResult {
    let (_root, first) = fixture().await?;
    let second = Recovery::new(first.store.clone(), first.server.clone());

    let disconnect = first.disconnect();
    tokio::pin!(disconnect);
    assert!(futures_util::poll!(&mut disconnect).is_pending());
    let first_pause = first.current_manual_pause();
    assert!(matches!(first.reconnect(), Err(error) if error.code() == "DISCONNECT_IN_PROGRESS"));
    first.acknowledge_parked(first_pause.epoch);
    disconnect.await?;

    assert_eq!(*first.state.borrow(), EnvironmentState::Disconnected);
    assert!(first.manually_disconnected());
    assert!(!second.manually_disconnected());
    assert!(second.ready().is_ok());
    assert!(matches!(
        first.ready(),
        Err(error) if error.code() == "ENVIRONMENT_DISCONNECTED"
    ));

    first.reconnect()?;
    assert!(!first.manually_disconnected());
    let new_disconnect = first.disconnect();
    tokio::pin!(new_disconnect);
    assert!(futures_util::poll!(&mut new_disconnect).is_pending());
    let second_pause = first.current_manual_pause();
    assert_ne!(first_pause.epoch, second_pause.epoch);
    first.acknowledge_parked(first_pause.epoch);
    assert!(!first.current_manual_pause().parked);
    first.acknowledge_parked(second_pause.epoch);
    new_disconnect.await?;

    first.store.close().await;
    Ok(())
}

#[tokio::test]
async fn manual_pause_during_retry_delay_stays_parked_until_explicit_reconnect() -> TestResult {
    let (_root, recovery) = fixture().await?;
    tokio::time::pause();

    let waiting = recovery.wait(&ClientError::Ssh(255));
    tokio::pin!(waiting);
    assert!(futures_util::poll!(&mut waiting).is_pending());
    assert!(matches!(
        *recovery.state.borrow(),
        EnvironmentState::Reconnecting {
            retry_in_ms: RETRY_DELAY_MS,
            ..
        }
    ));

    let disconnect = recovery.disconnect();
    tokio::pin!(disconnect);
    assert!(futures_util::poll!(&mut disconnect).is_pending());
    assert!(futures_util::poll!(&mut waiting).is_pending());
    assert_eq!(*recovery.state.borrow(), EnvironmentState::Disconnected);
    disconnect.await?;

    tokio::time::advance(Duration::from_secs(20)).await;
    assert!(futures_util::poll!(&mut waiting).is_pending());
    assert_eq!(recovery.attempts().await?, (0, 10));

    recovery.reconnect()?;
    waiting.await?;
    assert_eq!(recovery.attempts().await?, (1, 10));
    tokio::time::resume();
    recovery.store.close().await;
    Ok(())
}

#[tokio::test]
async fn parked_owner_acknowledges_a_new_pause_after_rapid_reconnect_click() -> TestResult {
    let (_root, recovery) = fixture().await?;
    let first = recovery.disconnect();
    tokio::pin!(first);
    assert!(futures_util::poll!(&mut first).is_pending());
    let first_epoch = recovery.current_manual_pause().epoch;
    recovery.acknowledge_parked(first_epoch);
    first.await?;

    let waiting = recovery.wait_until_resumed();
    tokio::pin!(waiting);
    assert!(futures_util::poll!(&mut waiting).is_pending());

    recovery.reconnect()?;
    let second = recovery.disconnect();
    tokio::pin!(second);
    assert!(futures_util::poll!(&mut second).is_pending());
    assert!(futures_util::poll!(&mut waiting).is_pending());
    assert_eq!(
        recovery.current_manual_pause().epoch,
        first_epoch.wrapping_add(1)
    );
    assert!(recovery.current_manual_pause().parked);
    second.await?;

    recovery.reconnect()?;
    waiting.await?;
    recovery.store.close().await;
    Ok(())
}

#[tokio::test]
async fn action_required_during_pause_cancels_pause_and_keeps_its_diagnosis() -> TestResult {
    let (_root, recovery) = fixture().await?;
    let disconnect = recovery.disconnect();
    tokio::pin!(disconnect);
    assert!(futures_util::poll!(&mut disconnect).is_pending());

    recovery.publish(EnvironmentState::ActionRequired {
        code: "REMOTE_IDENTITY_CHANGED".into(),
        message: "server identity changed".into(),
    });

    let error = disconnect
        .await
        .err()
        .ok_or("disconnect hid action-required")?;
    assert_eq!(error.code(), "REMOTE_IDENTITY_CHANGED");
    assert!(!recovery.manually_disconnected());
    assert!(matches!(
        &*recovery.state.borrow(),
        EnvironmentState::ActionRequired { code, message }
            if code == "REMOTE_IDENTITY_CHANGED" && message == "server identity changed"
    ));

    recovery.store.close().await;
    Ok(())
}
