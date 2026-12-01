#![cfg(unix)]

use remote_codex_adapter::{engine::Engine, program::Launch};
use remote_codex_test_support::{
    ProbeResult,
    model::{ModelFixture, function, message},
};
use serde_json::{Value, json};
use std::{env, time::Duration};
use tokio::sync::broadcast;

// Diagnostic reproduction against an isolated loopback model and non-Git workspace.
#[tokio::test]
#[ignore = "requires REMOTE_CODEX_TEST_BINARY and python3; isolated workspace and loopback model fixture"]
async fn capture_raw_shell_and_apply_patch_events_in_a_non_git_workspace() -> ProbeResult<()> {
    let program = Launch::new(env::var("REMOTE_CODEX_TEST_BINARY")?);
    let home = tempfile::tempdir()?;
    let workspace = tempfile::tempdir()?;
    let workspace_path = workspace.path().canonicalize()?;
    let cwd = workspace_path
        .to_str()
        .ok_or("temporary workspace path is not UTF-8")?;
    let shell_fixture = workspace_path.join("shell-event-fixture.txt");
    std::fs::write(workspace_path.join("native-existing.txt"), "before line\n")?;
    let model = ModelFixture::start().await?;
    std::fs::write(
        home.path().join("config.toml"),
        format!(
            "model=\"fixture-model\"\nmodel_provider=\"fixture\"\n[model_providers.fixture]\nname=\"Shell event fixture\"\nbase_url={}\nwire_api=\"responses\"\nrequires_openai_auth=false\n[analytics]\nenabled=false\n",
            serde_json::to_string(&model.base_url)?
        ),
    )?;
    model.script([
        function(
            "exec_command",
            json!({"cmd":r#"python3 -c 'from pathlib import Path; Path("shell-event-fixture.txt").write_text("RAW_SHELL_EVENT_FIXTURE_2026")'"#,"workdir":cwd}),
            None,
        ),
        message("Created shell-event-fixture.txt."),
    ])?;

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
        let shell_events = run_turn(
            &engine,
            &mut events,
            thread,
            "Create the fixture file using Python from a shell command.",
        )
        .await?;

        report_events("Python shell write", &shell_events);
        let file = std::fs::read_to_string(shell_fixture)?;
        assert_eq!(file, "RAW_SHELL_EVENT_FIXTURE_2026");
        let command_started = shell_events
            .iter()
            .find(|event| {
                event["method"] == "item/started"
                    && event["params"]["item"]["type"] == "commandExecution"
            })
            .ok_or("Shell commandExecution started event missing")?;
        let command_id = command_started["params"]["item"]["id"].clone();
        let command_completed = shell_events
            .iter()
            .find(|event| {
                event["method"] == "item/completed"
                    && event["params"]["item"]["type"] == "commandExecution"
                    && event["params"]["item"]["id"] == command_id
            })
            .ok_or("matching Shell commandExecution completed event missing")?;
        assert_eq!(command_completed["params"]["item"]["exitCode"], 0);

        let native_patch = "*** Begin Patch\n*** Add File: native-created.txt\n+plain text created by apply_patch\n*** Update File: native-existing.txt\n@@\n-before line\n+after line\n*** End Patch";
        model.script([
            function(
                "exec_command",
                json!({
                    "cmd":format!("apply_patch <<'PATCH'\n{native_patch}\nPATCH"),
                    "workdir":cwd
                }),
                None,
            ),
            message("Created and updated the native patch fixtures."),
        ])?;
        let native_events = run_turn(
            &engine,
            &mut events,
            thread,
            "Use the native apply_patch tool to create native-created.txt with one plain text line and change native-existing.txt from before line to after line.",
        )
        .await?;
        report_events("apply_patch invoked through exec_command", &native_events);
        let requests = model.requests()?;
        let request_tools: Vec<_> = requests
            .first()
            .and_then(|request| request["tools"].as_array())
            .into_iter()
            .flatten()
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
        assert!(requests.len() >= 4);
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    }
    .await;
    engine.shutdown().await;
    result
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
            raw.push(event);
        }
    })
    .await??;
    Ok(raw)
}
