mod support;
use remote_codex_protocol::{Call, Frame, RemoteConfig, Request, VERSION, codec};
use remote_codex_server::{paths, service::Service};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use support::{Peer, TestResult};

async fn call(service: &Arc<Service>, request: Request) -> remote_codex_server::Result<Value> {
    service
        .dispatch(&Call {
            protocol: VERSION,
            id: uuid::Uuid::new_v4().to_string(),
            profile: "test".into(),
            expected_identity: Some(service.store.identity.clone()),
            request,
        })
        .await
}

#[tokio::test]
#[ignore = "requires real Codex exec-server; uses only isolated temporary files"]
async fn native_execution_survives_detach_deduplicates_and_cancels() -> TestResult {
    let root = tempfile::Builder::new()
        .prefix("rc-native-exec-")
        .tempdir_in("/tmp")?;
    let workspace = root.path().join("workspace");
    paths::private(&workspace)?;
    let codex = std::env::split_paths(&std::env::var_os("PATH").ok_or("PATH missing")?)
        .map(|p| p.join("codex"))
        .find(|p| p.is_file())
        .ok_or("Codex required")?
        .canonicalize()?;
    let service = Service::open(&root.path().join("state")).await?;
    let socket = root.path().join("peer.sock");
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let supervisor = service.clone();
    let task = tokio::spawn(async move { supervisor.serve(listener).await });
    let test=async {
        call(&service,Request::Configure(RemoteConfig{revision:1,values:BTreeMap::from([("execution.mode".into(),"unrestricted".into()),("background".into(),"true".into())])})).await?;
        let channel=uuid::Uuid::new_v4().to_string();
        call(&service,Request::OpenExecution{ runtime: support::runtime(root.path(), &codex)?,channel:channel.clone(),revision:1,mcp:vec![]}).await?;
        let mut peer=Peer::attach(&socket,&service.store.identity,&channel,0).await?;
        peer.call("initialize",json!({"clientName":"remote-codex-test"})).await?;
        peer.send(&uuid::Uuid::new_v4().to_string(),json!({"method":"initialized","params":{}})).await?;
        let operation=uuid::Uuid::new_v4().to_string();
        let message=json!({"id":1,"method":"process/start","params":{"processId":"once","argv":["/bin/sh","-c","printf once >> count; sleep 2; printf finished > done; echo retained"],"cwd":url::Url::from_directory_path(&workspace).map_err(|_|"invalid URI")?.to_string(),"env":{"CODEX_THREAD_ID":"local-test-thread"},"tty":false}});
        peer.send(&operation,message.clone()).await?;peer.response().await?;
        let cursor=peer.detach().await?;
        call(&service,Request::PrepareUpdate).await?;
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert_eq!(tokio::fs::read_to_string(workspace.join("done")).await?,"finished");
        let mut peer=Peer::attach(&socket,&service.store.identity,&channel,cursor).await?;
        peer.send(&operation,message).await?;peer.response().await?;
        assert_eq!(tokio::fs::read_to_string(workspace.join("count")).await?,"once");
        let jobs=call(&service,Request::Jobs{thread:Some("local-test-thread".into())}).await?;
        assert_eq!(jobs[0]["state"],"completed");
        let output=call(&service,Request::JobOutput{id:jobs[0]["id"].as_str().ok_or("job ID missing")?.into(),after:0}).await?;
        assert!(!output["chunks"].as_array().ok_or("chunks missing")?.is_empty());
        peer.call("process/start",json!({"processId":"cancel","argv":["/bin/sh","-c","sleep 5; echo incorrect > cancelled"],"cwd":url::Url::from_directory_path(&workspace).map_err(|_|"invalid URI")?.to_string(),"env":{},"tty":false})).await?;
        peer.call("process/terminate",json!({"processId":"cancel"})).await?;
        peer.detach().await?;
        tokio::time::sleep(Duration::from_secs(6)).await;
        assert!(!workspace.join("cancelled").exists());
        Ok::<_,Box<dyn std::error::Error+Send+Sync>>(())
    }.await;
    service.shutdown().await;
    task.abort();
    test
}

fn fixture_executor(root: &Path) -> TestResult<PathBuf> {
    let program = root.join("fixture");
    std::fs::write(
        &program,
        r#"#!/bin/sh
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
    case "$line" in
        *'"method":"process/start"'*'"processId":"cancel"'*)
            printf '{"id":"%s","result":{"started":true}}\n' "$id"
            ;;
        *'"method":"process/terminate"'*'"processId":"cancel"'*)
            printf '%s\n' \
                '{"method":"process/output","params":{"processId":"cancel","seq":1,"stream":"stdout","chunk":"YQ=="}}' \
                '{"method":"process/output","params":{"processId":"cancel","seq":2,"stream":"stderr","chunk":"Yg=="}}' \
                '{"method":"process/exited","params":{"processId":"cancel","seq":3,"exitCode":143}}'
            ;;
        *'"method":"process/start"'*)
            printf '%s\n' \
                '{"method":"process/output","params":{"processId":"proc","seq":1,"stream":"stdout","chunk":"YQ=="}}' \
                '{"method":"process/output","params":{"processId":"proc","seq":2,"stream":"stderr","chunk":"Yg=="}}' \
                '{"method":"process/exited","params":{"processId":"proc","seq":3,"exitCode":17}}'
            printf '{"id":"%s","result":{"started":true}}\n' "$id"
            ;;
        *'"method":"environment/status"'*)
            if test "${last_pending_operation:-}" = "$id"; then
                printf '{"id":"%s","result":{"duplicate":true}}\n' "$id"
            fi
            last_pending_operation="$id"
            ;;
        *'"method":"fs/open"'*) printf '{"id":"%s","result":{"handleId":"stream"}}\n' "$id" ;;
        *) printf '{"id":"%s","result":{}}\n' "$id" ;;
    esac
done
"#,
    )?;
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700))?;
    Ok(program)
}

#[tokio::test]
async fn a_resumed_sandboxed_channel_can_restrict_an_unrestricted_default() -> TestResult {
    let root = tempfile::tempdir()?;
    let program = fixture_executor(root.path())?;
    let service = Service::open(&root.path().join("state")).await?;
    let socket = root.path().join("peer.sock");
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let task = tokio::spawn(service.clone().serve(listener));
    let result = tokio::time::timeout(Duration::from_secs(10), async {
        call(
            &service,
            Request::Configure(RemoteConfig {
                revision: 2,
                values: BTreeMap::from([("execution.mode".into(), "unrestricted".into())]),
            }),
        )
        .await?;
        let runtime = support::runtime(root.path(), &program)?;
        let sandboxed = |channel: &str| Request::OpenSandboxedExecution {
            channel: channel.into(),
            runtime: runtime.clone(),
            revision: 2,
            mcp: vec![],
        };
        for require_sandbox in [true, false] {
            let channel = uuid::Uuid::new_v4().to_string();
            let request = if require_sandbox {
                sandboxed(&channel)
            } else {
                Request::OpenExecution {
                    channel: channel.clone(),
                    runtime: runtime.clone(),
                    revision: 2,
                    mcp: vec![],
                }
            };
            call(&service, request).await?;
            let mut peer = Peer::attach(&socket, &service.store.identity, &channel, 0).await?;
            let write = peer.call("fs/writeFile", json!({})).await;
            if require_sandbox {
                assert!(write.is_err_and(|error| error.to_string().contains("SANDBOX_REQUIRED")));
                peer.call(
                    "fs/writeFile",
                    json!({"sandbox":{"permissions":{"type":"managed","file_system":{"type":"restricted"}}}}),
                )
                .await?;
            } else {
                write?;
                assert!(call(&service, sandboxed(&channel))
                    .await
                    .is_err_and(|error| error.code == "EXECUTION_CONFLICT"));
            }
        }
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    })
    .await;
    service.shutdown().await;
    task.abort();
    result?
}

#[tokio::test]
async fn cancel_job_terminates_a_live_process_and_retains_its_output() -> TestResult {
    let root = tempfile::tempdir()?;
    let program = fixture_executor(root.path())?;
    let service = Service::open(&root.path().join("state")).await?;
    let socket = root.path().join("peer.sock");
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let task = tokio::spawn(service.clone().serve(listener));
    let test = tokio::time::timeout(Duration::from_secs(10), async {
        call(
            &service,
            Request::Configure(RemoteConfig {
                revision: 1,
                values: BTreeMap::from([("execution.mode".into(), "sandboxed".into())]),
            }),
        )
        .await?;
        let channel = uuid::Uuid::new_v4().to_string();
        call(
            &service,
            Request::OpenExecution {
                runtime: support::runtime(root.path(), &program)?,
                channel: channel.clone(),
                revision: 1,
                mcp: vec![],
            },
        )
        .await?;
        let mut peer = Peer::attach(&socket, &service.store.identity, &channel, 0).await?;
        let started = peer.call("process/start", json!({
            "processId": "cancel",
            "sandbox": {"permissions": {"type": "managed", "file_system": {"type": "restricted"}}}
        })).await?;
        assert_eq!(started, json!({"started":true}));
        let jobs = call(&service, Request::Jobs { thread: None }).await?;
        assert_eq!(jobs[0]["state"], "running");
        let id = jobs[0]["id"].as_str().ok_or("missing job ID")?.to_owned();
        let cancel = Request::CancelJob { id: id.clone() };
        assert_eq!(call(&service, cancel.clone()).await?["cancelled"], true);

        loop {
            match peer.reader.next::<Frame>().await? {
                Some(Frame::Event { message, .. }) if message["method"] == "process/exited" => {
                    break;
                }
                Some(Frame::Event { .. }) => {}
                Some(Frame::Error(error)) => return Err(error.into()),
                _ => return Err("executor closed before process exit".into()),
            }
        }
        let output = |after| Request::JobOutput {
            id: id.clone(),
            after,
        };
        let page = call(&service, output(0)).await?;
        assert_eq!(page["job"]["state"], "failed");
        assert_eq!(page["job"]["exit_code"], 143);
        assert!(
            call(&service, cancel)
                .await
                .is_err_and(|error| error.code == "JOB_NOT_RUNNING")
        );
        assert_eq!(
            page["chunks"],
            json!([
                {"processId":"cancel","seq":1,"stream":"stdout","chunk":"YQ=="},
                {"processId":"cancel","seq":2,"stream":"stderr","chunk":"Yg=="}
            ])
        );
        let next = page["next_cursor"]
            .as_i64()
            .ok_or("missing output cursor")?;
        assert!(next > 0);
        let resumed = call(&service, output(next)).await?;
        assert_eq!(resumed["chunks"], json!([]));
        assert_eq!(resumed["next_cursor"], next);
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    })
    .await;
    service.shutdown().await;
    task.abort();
    test?
}

#[tokio::test]
async fn execution_batches_output_and_keeps_replay_and_overload_ordered() -> TestResult {
    let root = tempfile::tempdir()?;
    let program = fixture_executor(root.path())?;
    let service = Service::open(&root.path().join("state")).await?;
    let socket = root.path().join("peer.sock");
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let owner = service.clone();
    let task = tokio::spawn(async move { owner.serve(listener).await });
    let test = async {
        call(&service, Request::Configure(RemoteConfig {
            revision: 1,
            values: BTreeMap::from([("execution.mode".into(), "sandboxed".into())]),
        })).await?;
        let channel = uuid::Uuid::new_v4().to_string();
        call(&service, Request::OpenExecution {
            runtime: support::runtime(root.path(), &program)?,
            channel: channel.clone(),
            revision: 1,
            mcp: vec![],
        }).await?;
        let mut peer = Peer::attach(&socket, &service.store.identity, &channel, 0).await?;
        let operation = uuid::Uuid::new_v4().to_string();
        let sandbox = json!({"permissions":{"type":"managed","file_system":{"type":"restricted"}}});
        let message = json!({"id":1,"method":"process/start","params":{"processId":"proc","sandbox":sandbox}});
        let resend = |operation: &str, message| Frame::Execute {
            operation: operation.into(), message, replay: true, approval: None, permissions: None,
        };
        codec::write(&mut peer.writer, &resend(&operation, message.clone())).await?;
        let result = peer.response().await?;
        assert_eq!(result, json!({"started":true}));
        let history = service.store.execution_events(&channel, 0).await?;
        let [(receipt, accepted), (first, stdout), (second, stderr), (exited, exit), (last, response)] =
            history.as_slice() else { return Err("expected receipt, two chunks, exit and response".into()) };
        assert!(receipt < first && first < second && second < exited && exited < last);
        assert_eq!(accepted.pointer("/params/operation").and_then(Value::as_str), Some(operation.as_str()));
        assert_eq!(stdout["method"], "process/output");
        assert_eq!(stderr["method"], "process/output");
        assert_eq!(exit["method"], "process/exited");
        assert_eq!(response, &json!({"id":1,"result":result}));
        let jobs = service.store.jobs("test", None).await?;
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].state, "failed");
        assert_eq!(jobs[0].exit_code, Some(17));
        let output = service.store.job_output("test", &jobs[0].id, 0).await?;
        assert_eq!(output["chunks"], json!([
            {"processId":"proc","seq":1,"stream":"stdout","chunk":"YQ=="},
            {"processId":"proc","seq":2,"stream":"stderr","chunk":"Yg=="}
        ]));
        assert_eq!(output["chunks"], json!([stdout["params"], stderr["params"]]));

        codec::write(&mut peer.writer, &resend(&operation, message.clone())).await?;
        let automatic_cursor = expect_receipt(&mut peer, &operation).await?;

        peer.send(&operation, message.clone()).await?;
        assert_eq!(peer.response().await?, result);
        let replay = service.store.execution_events(&channel, automatic_cursor).await?;
        assert_eq!(replay.len(), 2);
        assert_eq!(replay[0].1, *response);
        assert_eq!(replay[1].1, *accepted);
        codec::write(&mut peer.writer, &Frame::Ack { cursor: *second }).await?;
        codec::write(&mut peer.writer, &Frame::Ack { cursor: *last }).await?;
        heartbeat(&mut peer).await?;
        let after_ack = replay[1].0;
        peer.send(&operation, message).await?;
        peer.call("capabilities/discoverV2", json!({})).await?;
        let events = service.store.execution_events(&channel, after_ack).await?;
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].1, *accepted);
        assert_eq!(service.store.jobs("test", None).await?.len(), 1);

        let pending_id = uuid::Uuid::new_v4().to_string();
        let pending = json!({"id":1,"method":"environment/status"});
        peer.send(&pending_id, pending.clone()).await?;
        expect_receipt(&mut peer, &pending_id).await?;
        codec::write(&mut peer.writer, &resend(&pending_id, pending)).await?;
        expect_receipt(&mut peer, &pending_id).await?;
        assert_eq!(peer.call("capabilities/discoverV2", json!({})).await?, json!({}));

        let handle = json!({"handleId":"stream"});
        let denied = peer.call("fs/writeBlock", handle.clone()).await;
        assert!(denied.is_err_and(|e| e.to_string().contains("SANDBOX_REQUIRED")));
        peer.call("fs/open", json!({"mode":"replace","sandbox":sandbox,"handleId":"stream"})).await?;
        peer.call("fs/writeBlock", handle.clone()).await?;
        peer.call("fs/close", handle.clone()).await?;
        let denied = peer.call("fs/writeBlock", handle).await;
        assert!(denied.is_err_and(|e| e.to_string().contains("SANDBOX_REQUIRED")));

        for _ in 0..65 {
            peer.send(&uuid::Uuid::new_v4().to_string(), json!({"id":1,"method":"environment/status"})).await?;
        }
        assert!(peer.response().await.is_err_and(|e| e.to_string().contains("EXECUTION_BUSY")));
        heartbeat(&mut peer).await?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    }.await;
    service.shutdown().await;
    task.abort();
    test
}

async fn expect_receipt(peer: &mut Peer, operation: &str) -> TestResult<i64> {
    tokio::time::timeout(Duration::from_secs(5), async {
        match peer.reader.next::<Frame>().await? {
            Some(Frame::Event { cursor, message }) => {
                assert_eq!(message, json!({"method":"remoteCodex/operationAccepted","params":{"operation":operation}}));
                peer.cursor = cursor;
                Ok(cursor)
            }
            _ => Err("expected automatic resend receipt".into()),
        }
    }).await?
}

async fn heartbeat(peer: &mut Peer) -> TestResult {
    codec::write(&mut peer.writer, &Frame::Heartbeat).await?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match peer.reader.next::<Frame>().await? {
                Some(Frame::Heartbeat) => return Ok(()),
                Some(Frame::Event { cursor, .. }) => peer.cursor = cursor,
                Some(Frame::Error(e)) => return Err(e.into()),
                _ => return Err("expected execution heartbeat".into()),
            }
        }
    })
    .await?
}
