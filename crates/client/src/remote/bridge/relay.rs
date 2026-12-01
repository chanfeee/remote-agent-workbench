use super::*;
use crate::{remote::Channel, ssh::SshHealth};
use futures_util::{SinkExt, StreamExt};
use remote_codex_core::session::EnvironmentState;
use remote_codex_protocol::{Frame, codec};
use serde_json::Value;
use std::collections::BTreeMap;
use tokio::net::TcpStream;
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

mod shell_changes;

use shell_changes::{ShellCorrelations, shell_changes};

pub(super) struct ShellChangesSink<'a> {
    store: &'a crate::store::LocalStore,
    server_id: &'a str,
    updates: &'a tokio::sync::broadcast::Sender<(String, String)>,
}

impl<'a> ShellChangesSink<'a> {
    pub(super) fn new(
        store: &'a crate::store::LocalStore,
        server_id: &'a str,
        updates: &'a tokio::sync::broadcast::Sender<(String, String)>,
    ) -> Self {
        Self {
            store,
            server_id,
            updates,
        }
    }
}

pub(super) async fn run(
    mut frontend: WebSocketStream<TcpStream>,
    route: &ExecutionRoute,
    id: &str,
    stopped: &mut watch::Receiver<bool>,
    context: &super::BridgeSessionContext,
    shell_sink: &ShellChangesSink<'_>,
    mut resume_existing_channel: bool,
) -> Result<()> {
    let mut cursor = 0;
    let mut manual = context.recovery.subscribe_manual_pause();
    if context.recovery.manually_disconnected() {
        let pause = context.recovery.current_manual_pause();
        context.recovery.acknowledge_parked(pause.epoch);
        context.recovery.wait_until_resumed().await?;
        resume_existing_channel = true;
    }
    if resume_existing_channel {
        route.inspect(id, cursor, &context.recovery).await?;
    }
    let mut backend = Some(attach(route, id, cursor, &context.recovery).await?);
    context.recovery.mark_transport_ready();
    let mut outbox = BTreeMap::<String, Frame>::new();
    let mut shell_correlations = ShellCorrelations::default();
    let mut heard = tokio::time::Instant::now();
    let mut heartbeat = tokio::time::interval(Duration::from_secs(10));
    loop {
        if context.recovery.manually_disconnected() {
            let pause = context.recovery.current_manual_pause();
            context.recovery.mark_transport_unavailable();
            drop(backend.take());
            context.recovery.acknowledge_parked(pause.epoch);
            context.recovery.wait_until_resumed().await?;
            backend = Some(if context.recovery.rebuilding() {
                route.inspect(id, cursor, &context.recovery).await?;
                attach(route, id, cursor, &context.recovery).await?
            } else {
                reconnect_channel(route, id, cursor, &context.recovery, true, None).await?
            });
            if context.recovery.manually_disconnected() {
                drop(backend.take());
                continue;
            }
            replay_outbox(
                backend.as_mut().ok_or(ClientError::RemoteResponse)?,
                &outbox,
                cursor,
            )
            .await?;
            if context.recovery.manually_disconnected() {
                drop(backend.take());
                continue;
            }
            heard = tokio::time::Instant::now();
            context.recovery.mark_transport_ready();
            continue;
        }
        let remote = route.current()?;
        let backend_ref = backend.as_mut().ok_or(ClientError::RemoteResponse)?;
        let mut inspect_immediately = false;
        let mut reconnect_error = None;
        let reconnect = tokio::select! {
            _ = stopped.changed() => break,
            changed = manual.changed() => {
                changed.map_err(|_| ClientError::RemoteResponse)?;
                false
            }
            incoming = frontend.next() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    if outbox.len() >= 64 { return Err(ClientError::Argument("execution queue is full")); }
                    let message: Value = serde_json::from_str(&text)?;
                    if forwards_account_credentials(&message) {
                        let response=serde_json::json!({"id":message["id"],"error":{"code":-32000,"message":"Codex account credentials must stay local; this execution request was not sent to the server"}});
                        frontend.send(Message::Text(response.to_string().into())).await.map_err(|_|ClientError::RemoteResponse)?;
                        continue;
                    }
                    let approval = context.approvals.take(&message)?.map(Box::new);
                    let permissions = if approval.is_none() {
                        match context.permissions.authorization(&message).await {
                            Ok(grant) => grant.map(Box::new),
                            Err(error) => {
                                let response=remote_codex_adapter::thread::response(message["id"].clone(), Err(error));
                                frontend.send(Message::Text(response.to_string().into())).await.map_err(|_|ClientError::RemoteResponse)?;
                                continue;
                            }
                        }
                    } else { None };
                    let required = if approval.is_some() { Some(remote_codex_protocol::COMMAND_APPROVAL_CAPABILITY) } else if permissions.is_some() { Some(remote_codex_protocol::SESSION_PERMISSIONS_CAPABILITY) } else { None };
                    if required.is_some_and(|required| !remote.identity.capabilities.iter().any(|c| c == required)) {
                        let response=serde_json::json!({"id":message["id"],"error":{"code":-32000,"message":"SERVICE_UPDATE_REQUIRED: the remote service must be updated to honor these permissions; no operation was run"}});
                        frontend.send(Message::Text(response.to_string().into())).await.map_err(|_|ClientError::RemoteResponse)?;
                        continue;
                    }
                    let operation = approval.as_ref().map(|a| a.id.clone()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                    let frame = Frame::Execute {operation:operation.clone(), message, replay:false, approval, permissions};
                    if let Frame::Execute { message, .. } = &frame {
                        shell_correlations.track_start(message);
                    }
                    outbox.insert(operation, frame.clone());
                    codec::write(&mut backend_ref.writer, &frame).await.is_err()
                }
                Some(Ok(Message::Ping(_))) => { frontend.flush().await.map_err(|_| ClientError::RemoteResponse)?; false }
                Some(Ok(Message::Pong(_))) => false,
                Some(Ok(Message::Close(_))) | None => break,
                _ => return Err(ClientError::RemoteResponse),
            },
            frame = backend_ref.reader.next::<Frame>() => match frame {
                Ok(Some(Frame::Event {cursor: next, message})) => {
                    heard = tokio::time::Instant::now();
                    if next > cursor {
                        match message["method"].as_str() {
                            Some("remoteCodex/operationAccepted") => {
                                if let Some(operation) = message.pointer("/params/operation").and_then(Value::as_str) { outbox.remove(operation); }
                            }
                            Some("remoteCodex/shellChanges") => {
                                if let Ok(update) = shell_changes(&message)
                                    && shell_correlations.matches(&update)
                                {
                                    shell_sink.store.save_shell_changes(
                                        shell_sink.server_id,
                                        &update.thread_id,
                                        &update.item_id,
                                        &update.changes,
                                    ).await?;
                                    if !update.changes.is_empty() {
                                        let _ = shell_sink.updates.send((update.thread_id, update.item_id));
                                    }
                                }
                            }
                            _ => {
                                shell_correlations.observe_response(&message);
                                shell_correlations.process_exited(&message);
                                frontend.send(Message::Text(message.to_string().into())).await.map_err(|_| ClientError::RemoteResponse)?;
                            }
                        }
                        cursor = next;
                    }
                    codec::write(&mut backend_ref.writer, &Frame::Ack {cursor}).await.is_err()
                }
                Ok(Some(Frame::Heartbeat)) => { heard = tokio::time::Instant::now(); false },
                Ok(Some(Frame::Error(fault))) if fault.code == "EXECUTION_LEDGER_BUSY" && !fault.outcome_unknown => {
                    reconnect_error = Some(fault.into());
                    inspect_immediately = true;
                    true
                }
                Ok(Some(Frame::Error(fault))) if matches!(fault.code.as_str(), "EXECUTION_REPLAY_EXPIRED" | "EXECUTION_ON_OTHER_NODE") => {
                    // The service may acknowledge Attach before it reads replay.
                    route.hold();
                    inspect_immediately = true;
                    true
                }
                Ok(Some(Frame::Error(fault))) => return Err(fault.into()),
                Ok(None) | Err(_) => true,
                _ => return Err(ClientError::RemoteResponse),
            },
            _ = heartbeat.tick() => remote.ssh.health() == SshHealth::Unhealthy || heard.elapsed() > Duration::from_secs(45) || codec::write(&mut backend_ref.writer, &Frame::Heartbeat).await.is_err(),
        };
        if context.recovery.manually_disconnected() {
            continue;
        }
        if reconnect {
            context.recovery.mark_transport_unavailable();
            drop(backend.take());
            loop {
                let restored = reconnect_channel(
                    route,
                    id,
                    cursor,
                    &context.recovery,
                    std::mem::take(&mut inspect_immediately),
                    reconnect_error.take(),
                )
                .await?;
                if context.recovery.manually_disconnected() {
                    drop(restored);
                    let pause = context.recovery.current_manual_pause();
                    context.recovery.acknowledge_parked(pause.epoch);
                    context.recovery.wait_until_resumed().await?;
                    continue;
                }
                backend = Some(restored);
                if replay_outbox(
                    backend.as_mut().ok_or(ClientError::RemoteResponse)?,
                    &outbox,
                    cursor,
                )
                .await
                .is_ok()
                {
                    context.recovery.mark_transport_ready();
                    heard = tokio::time::Instant::now();
                    break;
                }
                drop(backend.take());
            }
        }
    }
    // Preserve the native websocket's normal close semantics. A manual pause
    // parks inline above and only drops the owned remote channel.
    if let Some(mut backend) = backend {
        let _ = codec::write(&mut backend.writer, &Frame::Detach).await;
    }
    Ok(())
}

fn forwards_account_credentials(message: &Value) -> bool {
    ["/params/env", "/params/envPolicy/set"]
        .into_iter()
        .filter_map(|p| message.pointer(p).and_then(Value::as_object))
        .any(|env| {
            env.keys().any(|key| {
                matches!(
                    key.to_ascii_uppercase().as_str(),
                    "OPENAI_API_KEY" | "CODEX_API_KEY" | "CODEX_ACCESS_TOKEN" | "CODEX_AUTH_JSON"
                )
            })
        })
}

async fn attach_to(remote: &Remote, channel: &str, after: i64) -> Result<Channel> {
    let mut stream = remote.channel().await?;
    tokio::time::timeout(
        Duration::from_secs(15),
        stream.call(
            &remote.profile,
            Request::AttachExecution {
                channel: channel.into(),
                after,
            },
        ),
    )
    .await
    .map_err(|_| ClientError::Timeout)??;
    Ok(stream)
}

// A master can reconnect between inspect and attach, or before the native
// websocket first opens. Older services report an unknown outcome on a peer.
pub(super) async fn attach(
    route: &ExecutionRoute,
    id: &str,
    after: i64,
    recovery: &super::super::recovery::Recovery,
) -> Result<Channel> {
    let mut manual = recovery.subscribe_manual_pause();
    loop {
        if manual.borrow_and_update().requested {
            recovery.wait_until_resumed().await?;
            route.inspect(id, after, recovery).await?;
            continue;
        }
        let selected = route.current()?;
        let result = tokio::select! {
            biased;
            changed = manual.changed() => {
                changed.map_err(|_| ClientError::RemoteResponse)?;
                continue;
            }
            result = attach_to(&selected, id, after) => result,
        };
        if matches!(&result, Err(error) if matches!(error.code(), "OPERATION_OUTCOME_UNKNOWN" | "EXECUTION_ON_OTHER_NODE"))
        {
            route.inspect(id, after, recovery).await?;
            if !Arc::ptr_eq(&selected, &route.current()?) {
                continue;
            }
        }
        return result;
    }
}

async fn replay_outbox(
    backend: &mut Channel,
    outbox: &BTreeMap<String, Frame>,
    cursor: i64,
) -> Result<()> {
    if cursor > 0 {
        // Attach resumes after this cursor. Its previous acknowledgement may
        // still have been in flight when the old transport closed.
        codec::write(&mut backend.writer, &Frame::Ack { cursor }).await?;
    }
    for frame in outbox.values() {
        let mut frame = frame.clone();
        if let Frame::Execute { replay, .. } = &mut frame {
            *replay = true;
        }
        codec::write(&mut backend.writer, &frame).await?;
    }
    Ok(())
}

async fn reconnect_channel(
    route: &ExecutionRoute,
    id: &str,
    after: i64,
    recovery: &super::super::recovery::Recovery,
    immediate: bool,
    error: Option<ClientError>,
) -> Result<Channel> {
    let mut error = error.unwrap_or(ClientError::Ssh(255));
    let mut immediate = immediate;
    loop {
        let ledger_busy = error.code() == "EXECUTION_LEDGER_BUSY" && !error.outcome_is_unknown();
        if recovery.rebuilding() && !immediate && !ledger_busy {
            return Err(error);
        }
        if ledger_busy {
            route.hold();
            recovery.publish(EnvironmentState::Recovering {
                reason: "Waiting for the remote execution database lock to clear".into(),
            });
            if !immediate {
                let mut manual = recovery.subscribe_manual_pause();
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {},
                    result = manual.wait_for(|pause| pause.requested) => {
                        result.map_err(|_| ClientError::RemoteResponse)?;
                    }
                }
            }
        } else if !immediate {
            recovery.wait(&error).await?;
        }
        immediate = false;
        let result = async {
            route.inspect(id, after, recovery).await?;
            attach(route, id, after, recovery).await
        }
        .await;
        match result {
            Ok(channel) => return Ok(channel),
            Err(fault)
                if matches!(
                    fault.code(),
                    "EXECUTION_LOST"
                        | "EXECUTION_ON_OTHER_NODE"
                        | "EXECUTION_REPLAY_EXPIRED"
                        | "OPERATION_OUTCOME_UNKNOWN"
                ) =>
            {
                return Err(fault);
            }
            Err(fault) => error = fault,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_credentials_are_rejected_before_ssh_serialization() {
        for path in ["env", "envPolicy"] {
            let mut message = serde_json::json!({"params":{}});
            message["params"][path] = if path == "env" {
                serde_json::json!({"OPENAI_API_KEY":"never-send"})
            } else {
                serde_json::json!({"set":{"CODEX_ACCESS_TOKEN":"never-send"}})
            };
            assert!(forwards_account_credentials(&message));
        }
        assert!(!forwards_account_credentials(
            &serde_json::json!({"params":{"env":{"LANG":"en_US.UTF-8"}}})
        ));
    }
}
