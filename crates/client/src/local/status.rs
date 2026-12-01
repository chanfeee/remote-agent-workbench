use super::LocalRuntime;
use crate::{ClientError, Result};
use remote_codex_core::{
    desktop::SessionSnapshot,
    session::{EnvironmentState, SessionEvent},
};
use std::sync::Weak;

pub(super) fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

impl LocalRuntime {
    /// Reading local Codex status neither connects SSH nor starts an inference turn.
    pub(crate) async fn status(&self) -> Result<SessionSnapshot> {
        if self.closed.borrow().is_some() || *self.lease.revoked.borrow() {
            return self.snapshot();
        }
        let generation = self.current()?;
        let revision = self
            .intent
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?
            .limits_revision;
        let limits = generation.native.rate_limits().await;
        if self.current()?.bridge.channel == generation.bridge.channel {
            let mut intent = self
                .intent
                .lock()
                .map_err(|_| ClientError::RemoteResponse)?;
            if intent.limits_revision == revision {
                match limits {
                    Ok(limits) => {
                        intent.status.limits = limits;
                        intent.status.limits_error = None;
                        intent.status.limits_updated_at = Some(now());
                    }
                    Err(error) => intent.status.limits_error = Some(error.message),
                }
            }
        }
        self.snapshot()
    }
}

pub(super) async fn monitor(
    owner: Weak<LocalRuntime>,
    mut states: tokio::sync::watch::Receiver<EnvironmentState>,
) {
    let mut previous = EnvironmentState::Ready;
    while states.changed().await.is_ok() {
        let state = states.borrow_and_update().clone();
        let Some(runtime) = owner.upgrade() else {
            break;
        };
        // Publish the native terminal event only once the owner is waiting for
        // Retry. A user may submit immediately after seeing the failure.
        let failure_shown = match &state {
            EnvironmentState::ActionRequired { code, message }
                if code == "RECOVERY_RETRIES_EXHAUSTED" =>
            {
                runtime
                    .finish_disconnected_turn(Some(message))
                    .unwrap_or(false)
            }
            _ => false,
        };
        let _ = runtime.events.send(SessionEvent::EnvironmentChanged {
            state: state.clone(),
        });
        match &state {
            EnvironmentState::Disconnected => {
                runtime.announce("Remote execution manually disconnected.");
            }
            EnvironmentState::Reconnecting {
                attempt,
                max_attempts,
                retry_in_ms,
            } => {
                if matches!(previous, EnvironmentState::Ready) {
                    if let Err(error) = runtime.suspend_goal().await {
                        runtime.announce(&format!("Could not suspend goal: {error}"));
                    }
                    if let Ok(mut intent) = runtime.intent.lock() {
                        intent.disconnect();
                    }
                }
                if !matches!(previous, EnvironmentState::Reconnecting { attempt: old, .. } if old == *attempt)
                {
                    let delay = if *retry_in_ms > 0 {
                        format!(" · retry in {}s", retry_in_ms.div_ceil(1000))
                    } else {
                        String::new()
                    };
                    let prefix = if previous == EnvironmentState::Disconnected {
                        ""
                    } else {
                        "Connection lost. "
                    };
                    runtime.announce(&format!(
                        "{prefix}Reconnecting · attempt {attempt}/{max_attempts}{delay}"
                    ));
                }
            }
            EnvironmentState::Ready => {
                if !matches!(previous, EnvironmentState::Ready) {
                    runtime.mark_summary_dirty();
                    let resend = runtime
                        .intent
                        .lock()
                        .map(|mut intent| std::mem::take(&mut intent.resend_after_recovery))
                        .unwrap_or(false);
                    runtime.announce(if resend {
                        "Execution connection restored. Send your message again."
                    } else {
                        "Execution connection restored."
                    });
                    let _ = runtime.continue_interrupted(false).await;
                    super::events::restore_goal(&runtime).await;
                }
            }
            EnvironmentState::ActionRequired { message, .. } if !failure_shown => {
                runtime.announce(message)
            }
            EnvironmentState::ActionRequired { .. } => {}
            EnvironmentState::Closed => break,
            EnvironmentState::Recovering { .. } => {}
        }
        previous = state;
    }
}
