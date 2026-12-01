use crate::{
    ClientError, Result,
    config::{ConfigKey, ConfigValue},
    store::LocalStore,
};
use remote_codex_core::session::EnvironmentState;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Notify, watch};

mod manual;
pub(crate) use manual::ManualPause;

const RETRY_DELAY_MS: u64 = 5_000;

pub(crate) struct Recovery {
    pub(crate) state: watch::Sender<EnvironmentState>,
    manual_pause: watch::Sender<ManualPause>,
    transport_ready: watch::Sender<bool>,
    retry: Notify,
    store: LocalStore,
    server: String,
    attempts: Mutex<Option<Attempts>>,
    lifecycle: Mutex<()>,
    rebuilding: AtomicBool,
}

struct Attempts {
    used: u32,
    limit: u16,
}

impl Recovery {
    pub(crate) fn new(store: LocalStore, server: String) -> Self {
        Self {
            state: watch::channel(EnvironmentState::Ready).0,
            manual_pause: watch::channel(ManualPause::default()).0,
            transport_ready: watch::channel(false).0,
            retry: Notify::new(),
            store,
            server,
            attempts: Mutex::new(None),
            lifecycle: Mutex::new(()),
            rebuilding: AtomicBool::new(false),
        }
    }

    pub(crate) fn publish(&self, state: EnvironmentState) {
        let Ok(_lifecycle) = self.lifecycle.lock() else {
            return;
        };
        let mut pause = *self.manual_pause.borrow();
        if matches!(state, EnvironmentState::ActionRequired { .. }) && pause.requested {
            pause.requested = false;
            pause.parked = false;
            self.manual_pause.send_replace(pause);
            self.transport_ready.send_replace(false);
        }
        self.publish_locked(state, pause.requested);
    }

    pub(crate) fn begin_rebuild(&self) -> Result<bool> {
        let _lifecycle = self
            .lifecycle
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?;
        if self.manual_pause.borrow().requested || *self.state.borrow() == EnvironmentState::Closed
        {
            return Ok(false);
        }
        self.rebuilding.store(true, Ordering::Release);
        self.transport_ready.send_replace(false);
        Ok(true)
    }

    pub(crate) fn rebuilding(&self) -> bool {
        self.rebuilding.load(Ordering::Acquire)
    }

    pub(crate) fn finish_rebuild(&self) -> Result<()> {
        let _lifecycle = self
            .lifecycle
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?;
        self.rebuilding.store(false, Ordering::Release);
        if *self.transport_ready.borrow()
            && !self.manual_pause.borrow().requested
            && !matches!(
                *self.state.borrow(),
                EnvironmentState::ActionRequired { .. } | EnvironmentState::Closed
            )
        {
            self.publish_locked(EnvironmentState::Ready, false);
        }
        Ok(())
    }

    pub(crate) fn retry(&self) {
        // Wake the current wait without storing a permit for a later outage.
        self.retry.notify_waiters();
    }

    pub(crate) fn mark_transport_ready(&self) {
        let Ok(_lifecycle) = self.lifecycle.lock() else {
            return;
        };
        if !self.manual_pause.borrow().requested
            && !matches!(
                *self.state.borrow(),
                EnvironmentState::Closed | EnvironmentState::ActionRequired { .. }
            )
        {
            self.transport_ready.send_replace(true);
            if !self.rebuilding() {
                self.publish_locked(EnvironmentState::Ready, false);
            }
        }
    }

    pub(crate) fn mark_transport_unavailable(&self) {
        if let Ok(_lifecycle) = self.lifecycle.lock() {
            self.transport_ready.send_replace(false);
        }
    }

    pub(crate) async fn wait_for_transport_ready(&self) -> Result<()> {
        let mut ready = self.transport_ready.subscribe();
        let mut manual = self.manual_pause.subscribe();
        let mut state = self.state.subscribe();
        loop {
            match &*state.borrow_and_update() {
                EnvironmentState::Closed => {
                    return Err(remote_codex_protocol::Fault::new(
                        "SESSION_CLOSED",
                        "session control is no longer available",
                    )
                    .into());
                }
                EnvironmentState::ActionRequired { code, message }
                    if !matches!(
                        code.as_str(),
                        "EXECUTION_ON_OTHER_NODE" | "EXECUTION_REPLAY_EXPIRED"
                    ) =>
                {
                    return Err(remote_codex_protocol::Fault::new(code, message).into());
                }
                _ => {}
            }
            if *ready.borrow_and_update() && !self.manually_disconnected() {
                return Ok(());
            }
            tokio::select! {
                result = ready.changed() => result.map_err(|_| ClientError::RemoteResponse)?,
                result = manual.changed() => result.map_err(|_| ClientError::RemoteResponse)?,
                result = state.changed() => result.map_err(|_| ClientError::RemoteResponse)?,
            }
        }
    }

    pub(crate) fn ready(&self) -> Result<()> {
        let _lifecycle = self
            .lifecycle
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?;
        match &*self.state.borrow() {
            EnvironmentState::ActionRequired { code, message } => {
                Err(remote_codex_protocol::Fault::new(code, message).into())
            }
            EnvironmentState::Closed => Err(remote_codex_protocol::Fault::new(
                "SESSION_CLOSED",
                "session control is no longer available",
            )
            .into()),
            _ if self.manual_pause.borrow().requested => Err(
                remote_codex_protocol::Fault::new(
                    "ENVIRONMENT_DISCONNECTED",
                    "the remote execution environment was manually disconnected; reconnect before sending a new task",
                )
                .into(),
            ),
            EnvironmentState::Ready => Ok(()),
            _ => Err(remote_codex_protocol::Fault::new("ENVIRONMENT_NOT_READY", "execution environment is reconnecting or requires attention; no new turn was submitted").into()),
        }
    }

    /// Keep the live relay, replay cursor and outstanding operation IDs while
    /// waiting for a route back to the owner. Retry only authorizes another probe.
    pub(crate) async fn wait_for_execution_retry(
        &self,
        code: &'static str,
        message: String,
    ) -> Result<()> {
        let retried = self.retry.notified();
        let paused = {
            let _lifecycle = self
                .lifecycle
                .lock()
                .map_err(|_| ClientError::RemoteResponse)?;
            if *self.state.borrow() == EnvironmentState::Closed {
                return Err(remote_codex_protocol::Fault::new(
                    "SESSION_CLOSED",
                    "session control is no longer available",
                )
                .into());
            }
            let paused = self.manual_pause.borrow().requested;
            if !paused {
                self.publish_locked(
                    EnvironmentState::ActionRequired {
                        code: code.into(),
                        message,
                    },
                    false,
                );
            }
            paused
        };
        if paused {
            self.wait_until_resumed().await?;
        } else {
            retried.await;
        }
        Ok(())
    }

    /// Both transport reattachment and generation replacement consume this budget.
    /// A replacement's bridge must fail back to its owner instead of retrying in parallel.
    pub(crate) async fn wait(&self, error: &ClientError) -> Result<()> {
        if self.manually_disconnected() {
            let pause = *self.manual_pause.borrow();
            self.acknowledge_parked(pause.epoch);
            self.wait_until_resumed().await?;
        }
        // Register before publishing the state that enables the Retry button.
        let retried = self.retry.notified();
        tokio::pin!(retried);
        let mut manual = self.manual_pause.subscribe();
        let (used, limit) = self.attempts().await?;
        // Bridge transport errors arrive as Fault codes. Recover them and native
        // timeouts only after closing the failed generation, without replaying requests.
        let recoverable = transient(error)
            || (self.rebuilding()
                && (super::configuration::storage_busy(error)
                    || matches!(
                        error.code(),
                        "INVALID_REMOTE_RESPONSE"
                            | "CODEX_RESPONSE_TIMEOUT"
                            | "CODEX_CHANGED"
                            | "RUNTIME_UNAVAILABLE"
                            | "RECOVERY_RETRIES_EXHAUSTED"
                            | "RECOVERY_SETTINGS_UNCONFIRMED"
                    )));
        let wake = if !recoverable || used >= u32::from(limit) {
            let (code, message) = if let ClientError::RemoteFault(code, message, _) = error
                && code == "RECOVERY_RETRIES_EXHAUSTED"
            {
                (code.as_str(), message.clone())
            } else if recoverable {
                let noun = if limit == 1 { "attempt" } else { "attempts" };
                (
                    "RECOVERY_RETRIES_EXHAUSTED",
                    format!(
                        "Connection failed after {limit} {noun}. Send a message to try again. Last error: {error}"
                    ),
                )
            } else {
                (error.code(), error.to_string())
            };
            // The transport cannot park with a native tool call still waiting.
            // Let the session owner stop that backend before exposing Retry.
            if !self.rebuilding() {
                return Err(remote_codex_protocol::Fault::new(code, &message).into());
            }
            self.publish(EnvironmentState::ActionRequired {
                code: code.into(),
                message,
            });
            retried.await;
            Wake::Retry
        } else {
            self.publish(EnvironmentState::Reconnecting {
                attempt: used + 1,
                max_attempts: limit,
                retry_in_ms: RETRY_DELAY_MS,
            });
            let delay = tokio::time::sleep(Duration::from_millis(RETRY_DELAY_MS));
            tokio::pin!(delay);
            if self.manually_disconnected() {
                let pause = *self.manual_pause.borrow();
                self.acknowledge_parked(pause.epoch);
                self.wait_until_resumed().await?;
                Wake::ManualReconnect
            } else {
                loop {
                    tokio::select! {
                        _ = &mut delay => break Wake::Delay,
                        _ = &mut retried => break Wake::Retry,
                        changed = manual.changed() => {
                            changed.map_err(|_| ClientError::RemoteResponse)?;
                            if self.manually_disconnected() {
                                let pause = *self.manual_pause.borrow();
                                self.acknowledge_parked(pause.epoch);
                                self.wait_until_resumed().await?;
                                break Wake::ManualReconnect;
                            }
                        }
                    }
                }
            }
        };
        if wake == Wake::Retry {
            self.reset_attempts();
            self.attempts().await?;
        }
        let (attempt, max_attempts) = {
            let mut attempts = self
                .attempts
                .lock()
                .map_err(|_| ClientError::RemoteResponse)?;
            let attempts = attempts.as_mut().ok_or(ClientError::RemoteResponse)?;
            attempts.used += 1;
            (attempts.used, attempts.limit)
        };
        self.publish(EnvironmentState::Reconnecting {
            attempt,
            max_attempts,
            retry_in_ms: 0,
        });
        Ok(())
    }

    fn reset_attempts(&self) {
        if let Ok(mut attempts) = self.attempts.lock() {
            *attempts = None;
        }
    }

    async fn attempts(&self) -> Result<(u32, u16)> {
        if let Some(attempts) = self
            .attempts
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?
            .as_ref()
        {
            return Ok((attempts.used, attempts.limit));
        }
        let config = self.store.config_snapshot(&self.server).await?;
        let Some(ConfigValue::Integer(limit)) =
            config.effective.get(&ConfigKey::ReconnectMaxAttempts)
        else {
            return Err(ClientError::RemoteResponse);
        };
        let mut attempts = self
            .attempts
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?;
        let attempts = attempts.get_or_insert(Attempts {
            used: 0,
            limit: *limit,
        });
        Ok((attempts.used, attempts.limit))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Wake {
    Delay,
    Retry,
    ManualReconnect,
}

pub(crate) fn transient(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Ssh(255) | ClientError::Timeout | ClientError::RemoteResponse
    ) || matches!(error, ClientError::Io(e) if matches!(e.kind(), std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::NotConnected | std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::TimedOut))
        || matches!(error, ClientError::RemoteFault(code, _, _) if matches!(code.as_str(), "SSH_FAILED" | "SERVICE_UPDATE_BUSY" | "EXECUTION_BUSY" | "CAPACITY_EXCEEDED"))
}

#[cfg(test)]
mod tests;
