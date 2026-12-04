mod relay;
mod route;

#[cfg(all(test, unix))]
mod cluster_tests;

use route::ExecutionRoute;

use super::Remote;
use crate::{ClientError, Result};
use remote_codex_protocol::{
    AGENT_WORKSPACE_READ_CAPABILITY, ExecutionCommand, Fault, MAX_FRAME, Request,
    SANDBOXED_CHANNEL_CAPABILITY,
};
use std::{sync::Arc, time::Duration};
use tokio::{
    net::TcpListener,
    sync::{broadcast, watch},
};
use tokio_tungstenite::{
    accept_hdr_async_with_config,
    tungstenite::{
        handshake::server::{Request as Upgrade, Response},
        protocol::WebSocketConfig,
    },
};

/// Capability-addressed loopback endpoint consumed only by the local Codex.
pub(crate) struct Bridge {
    pub(crate) url: String,
    pub(crate) channel: String,
    pub(crate) workspace_read: Option<ExecutionCommand>,
    route: Arc<ExecutionRoute>,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
    pub(crate) finished: watch::Receiver<Option<remote_codex_protocol::Fault>>,
    pub(crate) shell_updates: broadcast::Sender<(String, String)>,
}

pub(crate) struct BridgeSessionContext {
    pub(crate) store: crate::store::LocalStore,
    pub(crate) approvals: Arc<crate::local::approvals::Approvals>,
    pub(crate) permissions: Arc<crate::local::permissions::Permissions>,
    pub(crate) recovery: Arc<super::recovery::Recovery>,
}

impl Bridge {
    pub(crate) fn supports_sandbox(remote: &Remote) -> bool {
        remote
            .identity
            .capabilities
            .iter()
            .any(|capability| capability == SANDBOXED_CHANNEL_CAPABILITY)
    }

    pub(crate) async fn start(
        remote: Arc<Remote>,
        (revision, require_sandbox, workspace, workspace_read): (i64, bool, &str, bool),
        runtime: remote_codex_protocol::ExecutionRuntime,
        mcp: Vec<remote_codex_protocol::ExecutionCommand>,
        context: BridgeSessionContext,
    ) -> Result<Self> {
        if require_sandbox && !Self::supports_sandbox(&remote) {
            let mut message =
                "update the remote execution service to resume this session with its saved sandbox"
                    .to_owned();
            if let Some(activity) = remote.deferred_activity() {
                message.push_str(&format!(
                    ". Running service version {:?} has {} active channel(s), {} unfinished job(s), and {} active transfer(s).",
                    remote.identity.version, activity.channels, activity.jobs, activity.transfers
                ));
            }
            return Err(Fault::new("SERVICE_UPDATE_REQUIRED", &message).into());
        }
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let capability = format!(
            "/{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let url = format!("ws://{}{}", listener.local_addr()?, capability);
        let channel = uuid::Uuid::new_v4().to_string();
        let workspace_read = workspace_read
            && remote
                .identity
                .capabilities
                .iter()
                .any(|capability| capability == AGENT_WORKSPACE_READ_CAPABILITY);
        let request = if workspace_read {
            Request::OpenAgentWorkspaceExecution {
                channel: channel.clone(),
                revision,
                runtime,
                mcp,
                workspace: workspace.to_owned(),
                require_sandbox,
            }
        } else if remote
            .identity
            .capabilities
            .iter()
            .any(|c| c == remote_codex_protocol::SHELL_CHANGES_CAPABILITY)
        {
            Request::OpenWorkspaceExecution {
                channel: channel.clone(),
                revision,
                runtime,
                mcp,
                workspace: workspace.to_owned(),
                require_sandbox,
            }
        } else if require_sandbox {
            Request::OpenSandboxedExecution {
                channel: channel.clone(),
                revision,
                runtime,
                mcp,
            }
        } else {
            Request::OpenExecution {
                channel: channel.clone(),
                revision,
                runtime,
                mcp,
            }
        };
        let mut response = remote.call(request).await?;
        let workspace_read = if workspace_read && response["channel"] == channel {
            response
                .get_mut("workspaceReadCommand")
                .and_then(|command| serde_json::from_value(command.take()).ok())
        } else {
            None
        };
        context.recovery.mark_transport_ready();
        let (stop, mut stopped) = watch::channel(false);
        let route = Arc::new(ExecutionRoute::new(remote.clone()));
        let connection = route.clone();
        let id = channel.clone();
        let server_id = remote.server.id.clone();
        let (finished, completion) = watch::channel(None);
        let (shell_updates, _) = broadcast::channel(64);
        let notify_shell_update = shell_updates.clone();
        let task = tokio::spawn(async move {
            let result: Result<()> = async {
            let mut manual = context.recovery.subscribe_manual_pause();
            let mut resumed_existing_channel = false;
            let mut preflighted_resume = false;
            loop {
                let pause = *manual.borrow_and_update();
                if pause.requested {
                    // No native websocket is attached yet. Keep the listener
                    // alive and acknowledge that this generation will not
                    // attach until the user explicitly reconnects.
                    context.recovery.acknowledge_parked(pause.epoch);
                    resumed_existing_channel = true;
                    preflighted_resume = false;
                    context.recovery.wait_until_resumed().await?;
                    continue;
                }
                if resumed_existing_channel && !preflighted_resume {
                    connection.inspect(&id, 0, &context.recovery).await?;
                    context.recovery.mark_transport_ready();
                    preflighted_resume = true;
                }
                let stream = tokio::select! {
                    incoming = listener.accept() => incoming?.0,
                    _ = stopped.changed() => return Ok(()),
                    changed = manual.changed() => {
                        changed.map_err(|_| ClientError::RemoteResponse)?;
                        continue;
                    }
                };
                let expected = capability.clone();
                let handshake = accept_hdr_async_with_config(
                    stream,
                    #[allow(clippy::result_large_err)]
                    // tungstenite fixes the callback error type.
                    move |request: &Upgrade, response: Response| {
                        if request.uri().path() != expected
                            || request.uri().query().is_some()
                            || request.headers().contains_key("origin")
                        {
                            let mut denied = tokio_tungstenite::tungstenite::http::Response::new(
                                Some("Forbidden".into()),
                            );
                            *denied.status_mut() =
                                tokio_tungstenite::tungstenite::http::StatusCode::FORBIDDEN;
                            return Err(denied);
                        }
                        Ok(response)
                    },
                    Some(
                        WebSocketConfig::default()
                            .max_message_size(Some(MAX_FRAME))
                            .max_frame_size(Some(MAX_FRAME)),
                    ),
                );
                let frontend = tokio::select! {
                    handshake = tokio::time::timeout(Duration::from_secs(5), handshake) => match handshake { Ok(Ok(ws)) => ws, _ => continue },
                    _ = stopped.changed() => return Ok(()),
                };
                resumed_existing_channel |= context.recovery.manually_disconnected();
                let shell_sink = relay::ShellChangesSink::new(
                    &context.store,
                    &server_id,
                    &notify_shell_update,
                );
                // An executor has one initialized native transport. Reconnection is
                // handled below that transport, never by replaying initialize.
                return relay::run(
                    frontend,
                    &connection,
                    &id,
                    &mut stopped,
                    &context,
                    &shell_sink,
                    resumed_existing_channel,
                )
                .await;
            }
            }.await;
            let fault = match result {
                Err(error) => error.into_fault(),
                Ok(()) => remote_codex_protocol::Fault::unknown("execution transport closed"),
            };
            context.recovery.mark_transport_unavailable();
            let pause = context.recovery.current_manual_pause();
            if pause.requested {
                // The relay has exited. Its owner handles the original fault
                // after an explicit reconnect, including any required diagnosis.
                context.recovery.acknowledge_parked(pause.epoch);
            }
            finished.send_replace(Some(fault));
        });
        Ok(Self {
            url,
            channel,
            workspace_read,
            route,
            stop,
            task,
            finished: completion,
            shell_updates,
        })
    }

    pub(crate) fn reattachment_pending(&self) -> bool {
        self.route.held()
    }

    pub(crate) async fn detach(&self) {
        self.close();
        if self.reattachment_pending() {
            return;
        }
        let Ok(remote) = self.route.current() else {
            return;
        };
        let _ = tokio::time::timeout(
            Duration::from_secs(3),
            remote.call(Request::DetachExecution {
                channel: self.channel.clone(),
            }),
        )
        .await;
    }

    pub(crate) fn close(&self) {
        let _ = self.stop.send(true);
        self.task.abort();
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.task.is_finished() {
            Err(ClientError::RemoteFault(
                "ENVIRONMENT_NOT_READY".into(),
                "execution environment is being restored; wait for recovery before sending a new task".into(),
                false,
            ))
        } else {
            Ok(())
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.close();
    }
}
