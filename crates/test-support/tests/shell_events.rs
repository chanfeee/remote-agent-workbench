#![cfg(unix)]

use remote_codex_adapter::{engine::Engine, program::Launch};
use remote_codex_test_support::{
    ProbeResult,
    model::{ModelFixture, function, message},
};
use serde_json::{Value, json};
use std::{env, os::unix::fs::PermissionsExt, path::Path, time::Duration};
use tokio::sync::broadcast;

// Diagnostic reproduction against an isolated loopback model and non-Git workspace.
#[tokio::test]
#[ignore = "requires REMOTE_CODEX_TEST_BINARY and python3; isolated workspace and loopback model fixture"]
async fn capture_raw_shell_and_apply_patch_events_in_a_non_git_workspace() -> ProbeResult<()> {
    let home = tempfile::tempdir_in("/tmp")?;
    let program = isolated_launch(home.path())?;
    let workspace = tempfile::tempdir_in("/tmp")?;
    let workspace_path = workspace.path().canonicalize()?;
    let cwd = workspace_path
        .to_str()
        .ok_or("temporary workspace path is not UTF-8")?;
    std::fs::write(workspace_path.join("shell-redirection.txt"), "old line\n")?;
    std::fs::write(workspace_path.join("native-existing.txt"), "before line\n")?;
    let model = ModelFixture::start().await?;
    std::fs::write(
        home.path().join("config.toml"),
        format!(
            "model=\"fixture-model\"\nmodel_provider=\"fixture\"\ncli_auth_credentials_store=\"file\"\n[model_providers.fixture]\nname=\"Shell event fixture\"\nbase_url={}\nwire_api=\"responses\"\nrequires_openai_auth=false\n[analytics]\nenabled=false\n",
            serde_json::to_string(&model.base_url)?
        ),
    )?;
    let (engine, _) = Engine::local(&program, home.path()).await?;
    let result = async {
        let mut events = engine.subscribe();
        let started = engine
            .call(
                "thread/start",
                json!({"cwd":cwd,"sandbox":"workspace-write","approvalPolicy":"never",
                    "runtimeWorkspaceRoots":[cwd]}),
            )
            .await?;
        let thread = started["thread"]["id"].as_str().ok_or("thread missing")?;
        for (operation, command, marker, file, contents) in [
            (
                "shell redirection",
                r"printf 'new line\n' > shell-redirection.txt",
                "shell-redirection.txt",
                "shell-redirection.txt",
                "new line\n",
            ),
            (
                "Python shell write",
                r#"python3 -I -c 'from pathlib import Path; name = f"computed-{6 * 7}.txt"; Path(name).write_text("computed content\n")'"#,
                "computed-",
                "computed-42.txt",
                "computed content\n",
            ),
        ] {
            model.script([shell_command(command, cwd), message("Fixture write completed.")])?;
            let shell_events = run_turn(&engine, &mut events, thread, operation).await?;
            report_events(operation, &shell_events);
            let done = completed_item(&shell_events, "commandExecution", |item| {
                item["command"].as_str().is_some_and(|command| command.contains(marker))
            })?;
            assert_eq!(done["exitCode"], 0);
            assert_eq!(std::fs::read_to_string(workspace_path.join(file))?, contents);
        }

        let native_patch = "*** Begin Patch\n*** Add File: native-created.txt\n+plain text created by apply_patch\n*** Update File: native-existing.txt\n@@\n-before line\n+after line\n*** End Patch";
        let requests = model.requests()?;
        let tools = requests.first().and_then(|request| request["tools"].as_array())
            .ok_or("missing advertised fixture tools")?;
        let direct_patch = tools.iter().any(|tool| tool["type"] == "custom" && tool["name"] == "apply_patch");
        let patch_call = if direct_patch {
            let id = format!("call_{}", uuid::Uuid::new_v4().simple());
            json!({"type":"custom_tool_call","id":id,"call_id":id,"name":"apply_patch","input":native_patch,"status":"completed"})
        } else {
            // Supported Codex builds can recognize this heredoc and emit native patch events.
            shell_command(&format!("apply_patch <<'PATCH'\n{native_patch}\nPATCH"), cwd)
        };
        model.script([
            patch_call,
            message("Created and updated the native patch fixtures."),
        ])?;
        let native_events = run_turn(
            &engine,
            &mut events,
            thread,
            "Use the native apply_patch tool to create native-created.txt with one plain text line and change native-existing.txt from before line to after line.",
        )
        .await?;
        let operation = if direct_patch { "native apply_patch" } else { "apply_patch heredoc" };
        report_events(operation, &native_events);
        let request_tools: Vec<_> = tools.iter()
            .map(|tool| {
                let functions = tool["tools"]
                    .as_array()
                    .map(|functions| {
                        functions
                            .iter()
                            .filter_map(|function| function["name"].as_str())
                            .collect::<Vec<_>>()
                            .join(",")
                    })
                    .unwrap_or_default();
                format!(
                    "type={} name={} namespace={} functions=[{}]",
                    tool["type"].as_str().unwrap_or(""),
                    tool["name"].as_str().unwrap_or(""),
                    tool["namespace"].as_str().unwrap_or(""),
                    functions
                )
            })
            .collect();
        eprintln!("Responses tool declaration summary: {request_tools:?}");
        let patch = completed_item(&native_events, "fileChange", |_| true)?;
        let changes = patch["changes"].as_array().ok_or("native patch changes missing")?;
        assert_eq!(changes.len(), 2);
        for (file, diff) in [
            ("native-created.txt", "plain text created by apply_patch"),
            ("native-existing.txt", "-before line\n+after line"),
        ] {
            let edit = changes.iter().find(|edit| {
                edit["path"].as_str().is_some_and(|path| Path::new(path).ends_with(file))
            }).ok_or_else(|| format!("native fileChange did not contain {file}"))?;
            assert!(edit["diff"].as_str().is_some_and(|value| value.contains(diff)));
        }
        let workspace_files = std::fs::read_dir(&workspace_path)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<std::io::Result<Vec<_>>>()?;
        eprintln!("Files in isolated workspace after native patch: {workspace_files:?}");
        assert_eq!(
            std::fs::read_to_string(workspace_path.join("native-created.txt"))?,
            "plain text created by apply_patch\n"
        );
        assert_eq!(
            std::fs::read_to_string(workspace_path.join("native-existing.txt"))?,
            "after line\n"
        );
        assert!(!workspace_path.join(".git").exists());
        assert!(model.requests()?.len() >= 6);
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    }
    .await;
    engine.shutdown().await;
    result
}

fn isolated_launch(home: &Path) -> ProbeResult<Launch> {
    let binary = std::fs::canonicalize(
        env::var_os("REMOTE_CODEX_TEST_BINARY").ok_or("Codex binary required")?,
    )?;
    let binary = shlex::try_quote(binary.to_str().ok_or("Codex binary path is not UTF-8")?)?;
    let script = home.join("fixture-codex");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nexec /usr/bin/env -i HOME=\"$CODEX_HOME\" CODEX_HOME=\"$CODEX_HOME\" TMPDIR=\"$CODEX_HOME\" PATH=\"$PATH\" NO_PROXY=127.0.0.1 {binary} \"$@\"\n"
        ),
    )?;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700))?;
    Ok(Launch::new(script))
}

fn shell_command(command: &str, cwd: &str) -> Value {
    function("exec_command", json!({"cmd":command,"workdir":cwd}), None)
}

fn completed_item<'a>(
    events: &'a [Value],
    kind: &str,
    matches: impl Fn(&Value) -> bool,
) -> ProbeResult<&'a Value> {
    let started = events
        .iter()
        .find_map(|event| {
            let item = &event["params"]["item"];
            (event["method"] == "item/started" && item["type"] == kind && matches(item))
                .then_some(item)
        })
        .ok_or_else(|| format!("{kind} started event missing"))?;
    let id = started["id"]
        .as_str()
        .ok_or("started item is missing its ID")?;
    events
        .iter()
        .find_map(|event| {
            let item = &event["params"]["item"];
            (event["method"] == "item/completed" && item["type"] == kind && item["id"] == id)
                .then_some(item)
        })
        .ok_or_else(|| format!("matching {kind} completed event missing").into())
}

// Report what the selected Codex publishes without requiring a diff for shell writes.
fn report_events(operation: &str, events: &[Value]) {
    let methods: Vec<_> = events
        .iter()
        .filter_map(|event| event["method"].as_str())
        .collect();
    let edits: Vec<_> = events
        .iter()
        .filter(|event| match event["method"].as_str() {
            Some("item/started" | "item/completed") => matches!(
                event["params"]["item"]["type"].as_str(),
                Some("commandExecution" | "fileChange")
            ),
            Some("turn/diff/updated" | "item/fileChange/patchUpdated") => true,
            _ => false,
        })
        .collect();
    eprintln!("Raw app-server notification methods for {operation}: {methods:?}");
    eprintln!("Raw command and file diff events for {operation}: {edits:?}");
}

async fn run_turn(
    engine: &Engine,
    events: &mut broadcast::Receiver<Value>,
    thread: &str,
    prompt: &str,
) -> ProbeResult<Vec<Value>> {
    let turn = engine
        .call(
            "turn/start",
            json!({"threadId":thread,"input":[{"type":"text","text":prompt}]}),
        )
        .await?;
    let turn_id = turn["turn"]["id"].as_str().ok_or("turn missing")?;
    let mut raw = Vec::new();
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let event = events.recv().await?;
            let complete = event["method"] == "turn/completed"
                && event["params"]["threadId"] == thread
                && event["params"]["turn"]["id"] == turn_id;
            if complete {
                let status = event["params"]["turn"]["status"].clone();
                raw.push(event);
                if status != "completed" {
                    report_events("failed turn", &raw);
                    return Err(format!("fixture turn ended with status {status}").into());
                }
                return Ok::<_, Box<dyn std::error::Error + Send + Sync>>(());
            }
            if event["params"]["threadId"] == thread && event["params"]["turnId"] == turn_id {
                raw.push(event);
            }
        }
    })
    .await??;
    Ok(raw)
}
