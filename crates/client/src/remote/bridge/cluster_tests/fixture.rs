use super::{Recovery, RelayFuture, TestResult};
use futures_util::{SinkExt, StreamExt};
use remote_codex_core::session::EnvironmentState;
use serde_json::Value;
use std::{error::Error, path::Path, time::Duration};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

pub(super) async fn next_text<S>(
    socket: &mut WebSocketStream<S>,
    relay: &mut RelayFuture<'_>,
) -> TestResult<Value>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            tokio::select! {
                result = relay.as_mut() => {
                    return Err(format!("relay ended before the expected message: {result:?}").into());
                }
                message = socket.next() => match message.ok_or("websocket closed")?? {
                    Message::Text(text) => return Ok(serde_json::from_str(&text)?),
                    Message::Ping(bytes) => socket.send(Message::Pong(bytes)).await?,
                    Message::Pong(_) => {}
                    Message::Close(_) => return Err("websocket closed before expected response".into()),
                    _ => return Err("unexpected binary websocket frame".into()),
                }
            }
        }
    })
    .await?
}

pub(super) async fn wait_for_action_required(
    recovery: &Recovery,
    relay: &mut RelayFuture<'_>,
    expected_code: &str,
) -> TestResult {
    let mut state = recovery.state.subscribe();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if matches!(&*state.borrow(), EnvironmentState::ActionRequired { code, .. } if code == expected_code) {
                assert!(futures_util::poll!(relay).is_pending());
                return Ok::<(), Box<dyn Error>>(());
            }
            tokio::select! {
                result = relay.as_mut() => {
                    return Err(format!("relay ended before Retry state: {result:?}").into());
                }
                changed = state.changed() => changed?,
            }
        }
    })
    .await??;
    Ok(())
}

pub(super) async fn wait_for_path(root: &Path, name: &str) -> TestResult {
    let path = root.join(name);
    tokio::time::timeout(Duration::from_secs(5), async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    Ok(())
}

pub(super) async fn wait_for_path_while_running(
    root: &Path,
    name: &str,
    relay: &mut RelayFuture<'_>,
    failure: &str,
) -> TestResult {
    let path = root.join(name);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if path.exists() {
                return Ok::<(), Box<dyn Error>>(());
            }
            tokio::select! {
                result = relay.as_mut() => {
                    return Err(format!("{failure}: relay ended ({result:?})").into());
                }
                _ = tokio::time::sleep(Duration::from_millis(10)) => {}
            }
        }
    })
    .await??;
    Ok(())
}

#[derive(Debug)]
pub(super) struct CallRecord {
    pub(super) node: String,
    value: Value,
}

impl CallRecord {
    pub(super) fn method(&self) -> Option<&str> {
        self.value.pointer("/request/method")?.as_str()
    }

    pub(super) fn channel(&self) -> Option<&str> {
        self.value.pointer("/request/params/channel")?.as_str()
    }

    pub(super) fn profile(&self) -> Option<&str> {
        self.value.get("profile")?.as_str()
    }

    pub(super) fn after(&self) -> Option<i64> {
        self.value.pointer("/request/params/after")?.as_i64()
    }
}

pub(super) fn calls(root: &Path) -> TestResult<Vec<CallRecord>> {
    traffic_records(root, "CALL")
}

pub(super) fn execute_frames(root: &Path) -> TestResult<Vec<Value>> {
    traffic_records(root, "FRAME")?
        .into_iter()
        .filter(|record| record.value["type"] == "execute")
        .map(|record| {
            if record.node != "node-a" {
                return Err("unexpected fixture operation frame".into());
            }
            Ok(record.value)
        })
        .collect()
}

fn traffic_records(root: &Path, kind: &str) -> TestResult<Vec<CallRecord>> {
    let path = root.join("traffic");
    let source = match std::fs::read_to_string(path) {
        Ok(source) => source,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    source
        .lines()
        .filter_map(|line| line.strip_prefix(&format!("{kind}\t")))
        .map(|line| {
            let (node, json) = line
                .split_once('\t')
                .ok_or("malformed fixture traffic record")?;
            Ok(CallRecord {
                node: node.into(),
                value: serde_json::from_str(json)?,
            })
        })
        .collect()
}
