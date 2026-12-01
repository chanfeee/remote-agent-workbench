use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ManualPause {
    pub(crate) epoch: u64,
    pub(crate) requested: bool,
    pub(crate) parked: bool,
}

impl Recovery {
    /// Request that the relay detach this execution channel and wait until it
    /// confirms the channel is parked. Repeated calls join the current epoch.
    pub(crate) async fn disconnect(&self) -> Result<()> {
        let mut manual = self.manual_pause.subscribe();
        let mut state = self.state.subscribe();
        let epoch = {
            let _lifecycle = self
                .lifecycle
                .lock()
                .map_err(|_| ClientError::RemoteResponse)?;
            match &*self.state.borrow() {
                EnvironmentState::Closed => return Err(closed().into()),
                EnvironmentState::ActionRequired { code, message } => {
                    return Err(remote_codex_protocol::Fault::new(code, message).into());
                }
                _ => {}
            }
            let current = *self.manual_pause.borrow();
            if current.requested {
                current.epoch
            } else {
                let epoch = current.epoch.wrapping_add(1);
                self.manual_pause.send_replace(ManualPause {
                    epoch,
                    requested: true,
                    parked: false,
                });
                self.transport_ready.send_replace(false);
                epoch
            }
        };

        loop {
            let pause = *manual.borrow_and_update();
            match &*state.borrow_and_update() {
                EnvironmentState::Closed => return Err(closed().into()),
                EnvironmentState::ActionRequired { code, message } => {
                    return Err(remote_codex_protocol::Fault::new(code, message).into());
                }
                _ => {}
            }
            if pause.epoch != epoch || !pause.requested {
                return Err(remote_codex_protocol::Fault::new(
                    "MANUAL_DISCONNECT_CANCELLED",
                    "the execution channel was reconnected before disconnect completed",
                )
                .into());
            }
            if pause.parked {
                return Ok(());
            }
            tokio::select! {
                result = manual.changed() => result.map_err(|_| ClientError::RemoteResponse)?,
                result = state.changed() => result.map_err(|_| ClientError::RemoteResponse)?,
            }
        }
    }

    /// Clear a completed manual pause. The relay will inspect and reattach the
    /// same channel; this does not create a retry permit for later failures.
    pub(crate) fn reconnect(&self) -> Result<()> {
        let _lifecycle = self
            .lifecycle
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?;
        let current = *self.manual_pause.borrow();
        if matches!(*self.state.borrow(), EnvironmentState::Closed) {
            return Err(closed().into());
        }
        if let EnvironmentState::ActionRequired { code, message } = &*self.state.borrow() {
            return Err(remote_codex_protocol::Fault::new(code, message).into());
        }
        if !current.requested {
            return Ok(());
        }
        if !current.parked {
            return Err(remote_codex_protocol::Fault::new(
                "DISCONNECT_IN_PROGRESS",
                "wait for the execution channel to disconnect before reconnecting",
            )
            .into());
        }
        self.manual_pause.send_replace(ManualPause {
            epoch: current.epoch,
            requested: false,
            parked: false,
        });
        self.publish_locked(
            EnvironmentState::Recovering {
                reason: "Reconnecting remote execution".into(),
            },
            false,
        );
        Ok(())
    }

    pub(crate) fn manually_disconnected(&self) -> bool {
        self.manual_pause.borrow().requested
    }

    pub(crate) fn current_manual_pause(&self) -> ManualPause {
        *self.manual_pause.borrow()
    }

    pub(crate) fn subscribe_manual_pause(&self) -> watch::Receiver<ManualPause> {
        self.manual_pause.subscribe()
    }

    /// Confirm that this exact pause epoch has stopped attaching or retrying.
    pub(crate) fn acknowledge_parked(&self, epoch: u64) {
        let Ok(_lifecycle) = self.lifecycle.lock() else {
            return;
        };
        let current = *self.manual_pause.borrow();
        if !current.requested || current.epoch != epoch || current.parked {
            return;
        }
        self.manual_pause.send_replace(ManualPause {
            parked: true,
            ..current
        });
        self.transport_ready.send_replace(false);
        self.publish_locked(EnvironmentState::Disconnected, current.requested);
    }

    /// Block continuation and recovery while a manual pause is active. Session
    /// close and terminal security diagnoses wake the wait with their error.
    pub(crate) async fn wait_until_resumed(&self) -> Result<()> {
        let mut manual = self.manual_pause.subscribe();
        let mut state = self.state.subscribe();
        loop {
            let pause = *manual.borrow_and_update();
            if !pause.requested {
                return Ok(());
            }
            // Every caller of this wait has already dropped the old channel or
            // is the supervisor between generations, so it can acknowledge a
            // new pause epoch even if watch coalesced a fast reconnect/pause.
            self.acknowledge_parked(pause.epoch);
            match &*state.borrow_and_update() {
                EnvironmentState::Closed => return Err(closed().into()),
                EnvironmentState::ActionRequired { code, message } => {
                    return Err(remote_codex_protocol::Fault::new(code, message).into());
                }
                _ => {}
            }
            tokio::select! {
                result = manual.changed() => result.map_err(|_| ClientError::RemoteResponse)?,
                result = state.changed() => result.map_err(|_| ClientError::RemoteResponse)?,
            }
        }
    }

    pub(super) fn publish_locked(&self, state: EnvironmentState, paused: bool) {
        let current_state = self.state.borrow().clone();
        if paused
            && matches!(
                state,
                EnvironmentState::Ready
                    | EnvironmentState::Reconnecting { .. }
                    | EnvironmentState::Recovering { .. }
            )
        {
            return;
        }
        self.state.send_if_modified(|current| {
            if current_state == EnvironmentState::Closed
                || (paused
                    && matches!(current_state, EnvironmentState::ActionRequired { .. })
                    && state == EnvironmentState::Disconnected)
                || *current == state
            {
                return false;
            }
            if state == EnvironmentState::Ready {
                self.reset_attempts();
                self.rebuilding.store(false, Ordering::Release);
            }
            *current = state;
            true
        });
    }
}

fn closed() -> remote_codex_protocol::Fault {
    remote_codex_protocol::Fault::new("SESSION_CLOSED", "session control is no longer available")
}
