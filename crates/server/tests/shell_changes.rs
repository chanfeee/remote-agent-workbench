mod support;

use remote_codex_protocol::{Call, RemoteConfig, Request, VERSION};
use remote_codex_server::service::Service;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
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
#[ignore = "uses REMOTE_CODEX_TEST_BINARY and an isolated local exec-server"]
async fn non_git_commands_replay_only_their_own_file_changes_even_on_nonzero_exit() -> TestResult {
    let tmp = tempfile::Builder::new()
        .prefix("raw-shell-")
        .tempdir_in("/tmp")?;
    let root = tmp.path().canonicalize()?;
    let workspace = root.join("workspace");
    std::fs::create_dir(&workspace)?;
    std::fs::write(workspace.join("edited.txt"), "old shell\n")?;
    std::fs::write(workspace.join("untouched.txt"), "existing work\n")?;
    let binary =
        PathBuf::from(std::env::var_os("REMOTE_CODEX_TEST_BINARY").ok_or("Codex binary required")?);
    let service = Service::open(&root.join("state")).await?;
    let socket = root.join("peer.sock");
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let supervisor = service.clone();
    let task = tokio::spawn(async move { supervisor.serve(listener).await });
    let result = run_commands(&service, &socket, &root, &workspace, &binary).await;
    service.shutdown().await;
    task.abort();
    result
}

async fn run_commands(
    service: &Arc<Service>,
    socket: &Path,
    root: &Path,
    workspace: &Path,
    binary: &Path,
) -> TestResult {
    let channel = uuid::Uuid::new_v4().to_string();
    call(
        service,
        Request::Configure(RemoteConfig {
            revision: 1,
            values: BTreeMap::from([("execution.mode".into(), "unrestricted".into())]),
        }),
    )
    .await?;
    call(
        service,
        Request::OpenWorkspaceExecution {
            channel: channel.clone(),
            runtime: support::runtime(root, binary)?,
            revision: 1,
            mcp: vec![],
            workspace: workspace.to_str().ok_or("invalid workspace")?.into(),
            require_sandbox: false,
        },
    )
    .await?;
    let mut peer = Peer::attach(socket, &service.store.identity, &channel, 0).await?;
    peer.call("initialize", json!({"clientName":"shell-diff-test"}))
        .await?;
    peer.send(
        &uuid::Uuid::new_v4().to_string(),
        json!({"method":"initialized","params":{}}),
    )
    .await?;
    let scenarios = [
        ("31000", workspace, "cat edited.txt", None, 0),
        (
            "31001",
            workspace,
            "printf 'new shell\\n' > edited.txt",
            Some(("edited.txt", "+new shell")),
            0,
        ),
        (
            "31003",
            workspace,
            "cat edited.txt > copied.txt",
            Some(("copied.txt", "+new shell")),
            0,
        ),
        (
            "31002",
            root,
            r#"python3 -c 'from pathlib import Path; Path("workspace", "computed-" + str(3*7) + ".txt").write_text("python content\n"); Path("outside.txt").write_text("outside")'; exit 7"#,
            Some(("computed-21.txt", "+python content")),
            7,
        ),
    ];
    let mut after = 0;
    let thread = uuid::Uuid::new_v4().to_string();
    for (process, directory, script, expected_change, exit_code) in scenarios {
        let call_id = format!("call_{process}");
        let cwd = url::Url::from_directory_path(directory)
            .map_err(|_| "invalid cwd")?
            .to_string();
        peer.call(
            "process/start",
            json!({
                "processId":process, "argv":["/bin/sh","-c",script], "cwd":cwd,
                "metadata":{"threadId":thread,"toolCallId":call_id},
                "env":{"CODEX_THREAD_ID":thread,"PATH":"/usr/bin:/bin"}, "tty":false
            }),
        )
        .await?;
        let events = tokio::time::timeout(
            Duration::from_secs(10),
            events_until_exit(service, &channel, after, process),
        )
        .await??;
        let (last, exit) = events
            .iter()
            .find(|(_, v)| v["method"] == "process/exited")
            .ok_or("missing exit")?;
        assert_eq!(exit["params"]["exitCode"], exit_code);
        let changes = events
            .iter()
            .filter(|(_, v)| v["method"] == "remoteCodex/shellChanges")
            .collect::<Vec<_>>();
        after = *last;
        let Some((file, expected)) = expected_change else {
            assert!(changes.is_empty());
            continue;
        };
        let [event] = changes.as_slice() else {
            return Err("expected one file change notification".into());
        };
        assert!(event.0 < *last);
        let params = &event.1["params"];
        assert_eq!(params["processId"], process);
        assert_eq!(params["threadId"], thread);
        assert_eq!(params["itemId"], call_id);
        let [change] = params["changes"]
            .as_array()
            .ok_or("missing file array")?
            .as_slice()
        else {
            return Err("expected precisely the file touched in this command".into());
        };
        assert_eq!(change["path"].as_str(), workspace.join(file).to_str());
        let diff = change["diff"].as_str().ok_or("missing diff")?;
        assert!(diff.contains(expected));
        if file == "edited.txt" {
            assert!(diff.contains("-old shell"));
        }
    }
    assert!(!workspace.join(".git").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("outside.txt"))?,
        "outside"
    );
    assert_eq!(
        std::fs::read_to_string(workspace.join("untouched.txt"))?,
        "existing work\n"
    );
    Ok(())
}

async fn events_until_exit(
    service: &Arc<Service>,
    channel: &str,
    after: i64,
    process: &str,
) -> TestResult<Vec<(i64, Value)>> {
    loop {
        let events = service.store.execution_events(channel, after).await?;
        if events.iter().any(|(_, event)| {
            event["method"] == "process/exited" && event["params"]["processId"] == process
        }) {
            return Ok(events);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
