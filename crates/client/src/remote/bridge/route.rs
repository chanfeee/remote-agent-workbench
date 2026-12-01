use super::Remote;
use crate::{ClientError, Result, remote::recovery::Recovery};
use remote_codex_core::session::EnvironmentState;
use remote_codex_protocol::{ExecutionStatus, Fault, Request};
use std::{
    future::Future,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

const REPLAY_EXPIRED_MESSAGE: &str = "The execution is still running, but earlier events are no longer available. Check Jobs and its output before reopening the conversation. Retry checks the original execution.";

/// Other sessions can keep using the shared SSH connection when this execution
/// needs a separate connection to its owning cluster node.
pub(super) struct ExecutionRoute {
    remote: RwLock<Arc<Remote>>,
    held: AtomicBool,
}

impl ExecutionRoute {
    pub(super) fn new(remote: Arc<Remote>) -> Self {
        Self {
            remote: RwLock::new(remote),
            held: AtomicBool::new(false),
        }
    }

    pub(super) fn current(&self) -> Result<Arc<Remote>> {
        Ok(self
            .remote
            .read()
            .map_err(|_| ClientError::RemoteResponse)?
            .clone())
    }

    pub(super) fn held(&self) -> bool {
        self.held.load(Ordering::Acquire)
    }

    pub(super) fn hold(&self) {
        self.held.store(true, Ordering::Release);
    }

    pub(super) async fn inspect(&self, id: &str, after: i64, recovery: &Recovery) -> Result<()> {
        let mut route = self.current()?;
        let (mut connected_node, mut status) =
            while_resumed(recovery, || inspect_current(&route, id)).await?;
        let mut interactive = false;

        'inspect: loop {
            match replay_state(&status, after) {
                ReplayState::Ready => {
                    self.held.store(false, Ordering::Release);
                    return Ok(());
                }
                ReplayState::Lost => {
                    self.held.store(false, Ordering::Release);
                    return Err(execution_lost(&status));
                }
                ReplayState::Expired => {
                    self.hold();
                    recovery.mark_transport_unavailable();
                    let mut message = REPLAY_EXPIRED_MESSAGE.to_owned();
                    loop {
                        recovery
                            .wait_for_execution_retry("EXECUTION_REPLAY_EXPIRED", message)
                            .await?;
                        recovery.publish(EnvironmentState::Recovering {
                            reason: "Checking the original execution".into(),
                        });
                        match while_resumed(recovery, || inspect_current(&route, id)).await {
                            Ok((node, next)) => {
                                connected_node = node;
                                status = next;
                                continue 'inspect;
                            }
                            Err(error) => {
                                // A failed check does not establish that the original work ended.
                                message =
                                    format!("{REPLAY_EXPIRED_MESSAGE}\nConnection check: {error}");
                            }
                        }
                    }
                }
                ReplayState::OtherNode => {
                    self.hold();
                    recovery.mark_transport_unavailable();
                    let owner = status.service_instance.clone();
                    let original_node = (route.identity.service_instance == owner
                        && !owner.is_empty())
                    .then(|| route.identity.hostname.clone())
                    .flatten();

                    loop {
                        recovery.wait_until_resumed().await?;
                        recovery.publish(EnvironmentState::Recovering {
                            reason: "Locating the original execution".into(),
                        });
                        let probe = || async {
                            let candidate = route.fresh_execution_route(interactive).await?;
                            let found = inspect(&candidate, id).await?;
                            Ok((candidate, found))
                        };
                        let detail = match while_resumed(recovery, probe).await {
                            Err(error) => Some(error),
                            Ok((candidate, found)) => {
                                connected_node.clone_from(&candidate.identity.hostname);
                                let state = replay_state(&found, after);
                                if found.service_instance != owner {
                                    Some(ClientError::RemoteResponse)
                                } else if matches!(state, ReplayState::OtherNode) {
                                    None
                                } else if matches!(state, ReplayState::Unknown)
                                    || (!matches!(state, ReplayState::Lost)
                                        && candidate.identity.service_instance != owner)
                                {
                                    Some(ClientError::RemoteResponse)
                                } else {
                                    route = Arc::new(candidate);
                                    self.replace_route(route.clone())?;
                                    status = found;
                                    continue 'inspect;
                                }
                            }
                        };
                        let message = node_retry_message(
                            original_node.as_deref(),
                            connected_node.as_deref(),
                            detail.as_ref(),
                        );
                        recovery
                            .wait_for_execution_retry("EXECUTION_ON_OTHER_NODE", message)
                            .await?;
                        interactive = true;
                    }
                }
                ReplayState::Unknown => return Err(ClientError::RemoteResponse),
            }
        }
    }

    fn replace_route(&self, remote: Arc<Remote>) -> Result<()> {
        *self
            .remote
            .write()
            .map_err(|_| ClientError::RemoteResponse)? = remote;
        Ok(())
    }
}

enum ReplayState {
    Ready,
    Expired,
    Lost,
    OtherNode,
    Unknown,
}

fn replay_state(status: &ExecutionStatus, after: i64) -> ReplayState {
    match status.state.as_str() {
        "running" if after >= status.replay_floor => ReplayState::Ready,
        "running" => ReplayState::Expired,
        "lost" => ReplayState::Lost,
        "other_node" => ReplayState::OtherNode,
        _ => ReplayState::Unknown,
    }
}

fn execution_lost(status: &ExecutionStatus) -> ClientError {
    Fault {
        code: "EXECUTION_LOST".into(),
        message: status
            .reason
            .clone()
            .unwrap_or_else(|| "execution was lost".into()),
        outcome_unknown: true,
    }
    .into()
}

async fn inspect(remote: &Remote, id: &str) -> Result<ExecutionStatus> {
    let value = remote
        .call(Request::InspectExecution { channel: id.into() })
        .await?;
    let status: ExecutionStatus = serde_json::from_value(value)?;
    if status.channel != id {
        return Err(ClientError::RemoteResponse);
    }
    Ok(status)
}

async fn inspect_current(remote: &Remote, id: &str) -> Result<(Option<String>, ExecutionStatus)> {
    let connected = remote.recover(false).await?;
    Ok((connected.hostname, inspect(remote, id).await?))
}

/// Acknowledge a manual pause after dropping the in-flight SSH probe, then
/// restart the same check only when the user reconnects the session.
async fn while_resumed<T, F: Future<Output = Result<T>>>(
    recovery: &Recovery,
    mut probe: impl FnMut() -> F,
) -> Result<T> {
    let mut manual = recovery.subscribe_manual_pause();
    loop {
        recovery.wait_until_resumed().await?;
        tokio::select! {
            biased;
            pause = manual.wait_for(|state| state.requested) => {
                pause.map_err(|_| ClientError::RemoteResponse)?;
            }
            result = probe() => return result,
        }
    }
}

fn node_retry_message(
    original_node: Option<&str>,
    connected_node: Option<&str>,
    detail: Option<&ClientError>,
) -> String {
    let mut message = String::from(
        "The execution belongs to a different cluster node. Check Jobs. Retry uses the configured SSH alias to reconnect to the original execution.",
    );
    for (label, name) in [
        ("Original node", original_node),
        ("Connected node", connected_node),
    ] {
        if let Some(name) = name.filter(|s| {
            !s.is_empty()
                && s.len() <= 255
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
        }) {
            message.push_str(&format!("\n{label}: {name}"));
        }
    }
    if let Some(error) = detail {
        message.push_str(&format!("\nConnection check: {error}"));
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(state: &str, replay_floor: i64) -> ExecutionStatus {
        ExecutionStatus {
            channel: "channel".into(),
            service_instance: "service".into(),
            boot_id: "boot".into(),
            state: state.into(),
            reason: None,
            replay_floor,
            unknown_operations: 0,
            evidence_available: true,
        }
    }

    #[test]
    fn running_execution_with_expired_cursor_is_retryable_not_lost() {
        assert!(matches!(
            replay_state(&status("running", 12), 11),
            ReplayState::Expired
        ));
    }

    #[test]
    fn only_confirmed_lost_execution_is_classified_as_lost() {
        assert!(matches!(
            replay_state(&status("lost", 0), 0),
            ReplayState::Lost
        ));
        assert!(matches!(
            replay_state(&status("running", 12), 12),
            ReplayState::Ready
        ));
    }
}
