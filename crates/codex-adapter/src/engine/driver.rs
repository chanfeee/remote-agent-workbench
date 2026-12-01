use super::{Answer, CommandMessage, MAX_MESSAGE_BYTES, Request, trace::DriverTrace};
use remote_codex_platform::process::Child;
use remote_codex_protocol::{Fault, codec};
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::{
    io::{AsyncWrite, BufReader},
    sync::{broadcast, mpsc, oneshot},
};

pub(super) async fn run(
    mut child: Child,
    mut commands: mpsc::Receiver<CommandMessage>,
    events: broadcast::Sender<Value>,
) {
    let Some(mut stdin) = child.stdin().take() else {
        return;
    };
    let Some(stdout) = child.stdout().take() else {
        return;
    };
    let mut stdout = codec::Reader::with_limit(BufReader::new(stdout), MAX_MESSAGE_BYTES);
    let mut pending: HashMap<u64, oneshot::Sender<Answer>> = HashMap::new();
    let mut trace = DriverTrace::default();
    let mut failure = None;
    let mut expected_stop = false;
    loop {
        tokio::select! {
            command = commands.recv() => {
                let written = match command {
                    Some(CommandMessage::Request(request)) => {
                        write_request(&mut stdin, request, &mut pending, &mut trace).await
                    },
                    Some(CommandMessage::Send(value)) => codec::write_with_limit(&mut stdin, &value, MAX_MESSAGE_BYTES).await,
                    Some(CommandMessage::Stop) | None => { expected_stop = true; break; },
                };
                if let Err(error) = written {
                    failure = Some(protocol_failure("write", &error)); break;
                }
            }
            message = stdout.next::<Value>() => {
                let mut value = match message {
                    Ok(Some(value)) => value,
                    Ok(None) => break,
                    Err(error) => { failure = Some(protocol_failure("read", &error)); break; },
                };
                if value.get("method").is_some() {
                    trace.notification(&value);
                    let _ = events.send(value);
                } else if let Some(id) = value.get("id").and_then(Value::as_u64) {
                    trace.response(id, value.get("result"));
                    if let Some(answer) = pending.remove(&id) {
                        let result = match (value.get("result"), value.get("error")) {
                            (Some(_), None) => Ok(value["result"].take()),
                            (None, Some(error)) => {
                                let message = error["message"].as_str().unwrap_or("Codex rejected the operation").to_owned();
                                let message:String=message.chars().filter(|c|!c.is_control()).take(1000).collect();
                                Err(Fault::new("CODEX_REQUEST_FAILED", &message))
                            },
                            _ => Err(Fault::unknown("invalid Codex response")),
                        };
                        let _ = answer.send(result);
                    }
                } else { failure = Some(Fault::unknown("local Codex sent an invalid RPC envelope")); break; }
            }
        }
    }
    // Closing stdin lets Codex flush its rollout and database before exit.
    drop(stdin);
    let status = match tokio::time::timeout(std::time::Duration::from_secs(2), child.wait()).await {
        Ok(Ok(status)) => Some(status),
        _ => {
            let _ = Box::into_pin(child.kill()).await;
            None
        }
    };
    if !expected_stop && failure.is_none() {
        let detail = status.map_or_else(|| "exit status unavailable".into(), |s| s.to_string());
        failure = Some(Fault::unknown(&format!(
            "local Codex exited unexpectedly ({detail})"
        )));
    }
    let _ = events.send(json!({"method":"remoteCodex/engineClosed","params":{"fault":failure}}));
    for (_, answer) in pending {
        let _ = answer.send(Err(failure.clone().unwrap_or_else(|| {
            Fault::unknown("local Codex stopped before acknowledging the request")
        })));
    }
}

async fn write_request(
    stdin: &mut (impl AsyncWrite + Unpin),
    request: Request,
    pending: &mut HashMap<u64, oneshot::Sender<Answer>>,
    trace: &mut DriverTrace,
) -> std::io::Result<()> {
    let Request {
        id,
        method,
        params,
        answer,
        trace: turn,
    } = request;
    if let Some(answer) = answer {
        if answer.is_closed() {
            return Ok(());
        }
        pending.retain(|_, tx| !tx.is_closed());
        trace.retain_pending(|id| pending.contains_key(id));
        if pending.len() >= 64 {
            let _ = answer.send(Err(Fault::new(
                "ENGINE_BUSY",
                "too many pending Codex requests",
            )));
            return Ok(());
        }
        pending.insert(id, answer);
    }
    codec::write_with_limit(
        stdin,
        &json!({"id":id,"method":method,"params":params}),
        MAX_MESSAGE_BYTES,
    )
    .await?;
    if let Some(turn) = turn {
        trace.written(id, turn);
    }
    Ok(())
}

fn protocol_failure(operation: &str, error: &std::io::Error) -> Fault {
    Fault {
        code: "CODEX_PROTOCOL_ERROR".into(),
        message: format!("local Codex protocol {operation} failed: {error}"),
        outcome_unknown: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn driver_skips_closed_waiter_but_writes_detached_interrupt() -> std::io::Result<()> {
        let (answer, waiter) = oneshot::channel();
        drop(waiter);
        let mut output = Vec::new();
        let mut pending = HashMap::new();
        let mut trace = DriverTrace::default();
        let request = Request {
            id: 1,
            method: "turn/interrupt".into(),
            params: json!({"turnId":"test"}),
            answer: Some(answer),
            trace: None,
        };
        write_request(&mut output, request, &mut pending, &mut trace).await?;
        assert!(output.is_empty());
        assert!(pending.is_empty());
        let interrupt = Request {
            id: 2,
            method: "turn/interrupt".into(),
            params: json!({"turnId":"test"}),
            answer: None,
            trace: None,
        };
        write_request(&mut output, interrupt, &mut pending, &mut trace).await?;
        assert_eq!(
            serde_json::from_slice::<Value>(&output)?,
            json!({"id":2,"method":"turn/interrupt","params":{"turnId":"test"}})
        );
        assert!(pending.is_empty());
        Ok(())
    }
}
