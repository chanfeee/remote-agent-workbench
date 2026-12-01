mod relay;

use super::Remote;
use crate::{ClientError, Result};
use remote_codex_protocol::{Fault, MAX_FRAME, Request, SANDBOXED_CHANNEL_CAPABILITY};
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
    remote: Arc<Remote>,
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
    pub(crate) async fn start(
        remote: Arc<Remote>,
        (revision, require_sandbox, workspace): (i64, bool, &str),
        runtime: remote_codex_protocol::ExecutionRuntime,
        mcp: Vec<remote_codex_protocol::ExecutionCommand>,
        context: BridgeSessionContext,
    ) -> Result<Self> {
        if require_sandbox
            && !remote
                .identity
                .capabilities
                .iter()
                .any(|capability| capability == SANDBOXED_CHANNEL_CAPABILITY)
        {
            return Err(Fault::new(
                "SERVICE_UPDATE_REQUIRED",
                "update the remote execution service to resume this session with its saved sandbox",
            )
            .into());
        }
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let capability = format!(
            "/{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let url = format!("ws://{}{}", listener.local_addr()?, capability);
        let channel = uuid::Uuid::new_v4().to_string();
        let request = if remote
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
        remote.call(request).await?;
        let (stop, mut stopped) = watch::channel(false);
        let connection = remote.clone();
        let id = channel.clone();
        let server_id = remote.server.id.clone();
        let (finished, completion) = watch::channel(None);
        let (shell_updates, _) = broadcast::channel(64);
        let notify_shell_update = shell_updates.clone();
        let task = tokio::spawn(async move {
            let result: Result<()> = async {
            loop {
                let stream = tokio::select! {
                    incoming = listener.accept() => incoming?.0,
                    _ = stopped.changed() => return Ok(()),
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
                )
                .await;
            }
            }.await;
            let fault = match result {
                Err(error) => error.into_fault(),
                Ok(()) => remote_codex_protocol::Fault::unknown("execution transport closed"),
            };
            finished.send_replace(Some(fault));
        });
        Ok(Self {
            url,
            channel,
            remote,
            stop,
            task,
            finished: completion,
            shell_updates,
        })
    }

    pub(crate) async fn detach(&self) {
        self.close();
        let _ = tokio::time::timeout(
            Duration::from_secs(3),
            self.remote.call(Request::DetachExecution {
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
