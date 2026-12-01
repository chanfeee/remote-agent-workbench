use super::*;
use serde_json::json;

#[test]
fn subagent_records_show_the_action_prompt_threads_and_agent_states()
-> Result<(), Box<dyn std::error::Error>> {
    let spawn = project(&json!({
        "id":"spawn", "type":"collabAgentToolCall", "tool":"spawnAgent",
        "senderThreadId":"parent", "receiverThreadIds":["child"], "prompt":"Review the API",
        "agentsStates":{"child":{"status":"pendingInit","message":null}}, "status":"inProgress"
    }))
    .ok_or("spawn missing")?;
    assert_eq!(spawn.title, "Subagent · Spawn");
    assert_eq!(
        spawn.input.as_deref(),
        Some("Review the API\n\nFrom parent\n\nTo child")
    );
    assert_eq!(spawn.output, "child · starting");
    assert_eq!(spawn.status, "inProgress");
    let wait = project(&json!({
        "id":"wait", "type":"collabAgentToolCall", "tool":"wait", "senderThreadId":"parent",
        "receiverThreadIds":["child","helper"], "prompt":null, "status":"completed",
        "agentsStates":{"child":{"status":"completed","message":"API reviewed"},"helper":{"status":"running"}}
    }))
    .ok_or("wait missing")?;
    assert_eq!(wait.title, "Subagent · Wait");
    assert_eq!(
        wait.input.as_deref(),
        Some("From parent\n\nTo child, helper")
    );
    assert_eq!(
        wait.output,
        "child · completed\nAPI reviewed\n\nhelper · running"
    );
    assert_eq!(wait.status, "completed");
    Ok(())
}

#[test]
fn web_actions_keep_queries_links_and_unrecognized_results()
-> Result<(), Box<dyn std::error::Error>> {
    let search = project(&json!({"id":"search","type":"webSearch","query":"fallback",
        "action":{"type":"search","queries":["Rust async","Rust cancellation"]},
        "results":[{"title":"Rust book","url":"https://doc.rust-lang.org/book/","snippet":"Official guide"},
            {"type":"answer","text":"Additional search context"},
            {"title":"Not a web link","url":"file:///tmp/private"}]
    })).ok_or("search missing")?;
    assert_eq!(search.title, "Search the web · Rust async");
    assert_eq!(
        search.input.as_deref(),
        Some("Rust async\nRust cancellation")
    );
    assert_eq!(search.links.len(), 1);
    assert_eq!(
        search.links[0].description.as_deref(),
        Some("Official guide")
    );
    assert!(search.output.contains("Additional search context"));
    for (action, title) in [
        (
            json!({"type":"openPage","url":"https://example.com/"}),
            "Open webpage · https://example.com/",
        ),
        (
            json!({"type":"findInPage","url":"https://example.com/","pattern":"runtime"}),
            "Find in page · runtime",
        ),
    ] {
        let item = project(&json!({"id":"page","type":"webSearch","query":"","action":action}))
            .ok_or("page missing")?;
        assert_eq!(item.title, title);
        assert_eq!(item.links.len(), 1);
    }
    let empty = project(&json!({"id":"empty","type":"webSearch","query":"","action":null}))
        .ok_or("empty search missing")?;
    assert!(empty.input.is_none() && empty.output.is_empty() && empty.links.is_empty());
    assert!(empty.status.is_empty());
    Ok(())
}

#[test]
fn execution_records_have_readable_input_results_and_errors()
-> Result<(), Box<dyn std::error::Error>> {
    let command = project(
        &json!({"id":"cmd","type":"commandExecution","command":"touch hello.txt",
        "cwd":"/workspace/test","exitCode":0,"status":"completed","aggregatedOutput":null}),
    )
    .ok_or("command missing")?;
    assert_eq!(
        command.input.as_deref(),
        Some("touch hello.txt\n\nDirectory: /workspace/test\nExit code: 0")
    );
    assert!(command.output.is_empty());
    let dynamic = project(
        &json!({"id":"dynamic","type":"dynamicToolCall","namespace":"tools",
        "tool":"inspect","arguments":{"path":"src"},"contentItems":[
            {"type":"inputText","text":"Two files found"},
            {"type":"inputImage","imageUrl":"data:image/png;base64,private-payload"}
        ]}),
    )
    .ok_or("dynamic tool missing")?;
    assert_eq!(dynamic.title, "tools · inspect");
    assert_eq!(dynamic.input.as_deref(), Some("{\n  \"path\": \"src\"\n}"));
    assert!(dynamic.output.contains("Two files found") && dynamic.output.contains("Image result"));
    assert!(!dynamic.output.contains("private-payload"));
    let mcp = project(&json!({"id":"mcp","type":"mcpToolCall","server":"docs","tool":"search",
        "arguments":{"q":"rust"},"status":"failed","result":{"content":[{"type":"text","text":"Partial result"}]},
        "error":{"message":"Request timed out"}})).ok_or("mcp missing")?;
    assert_eq!(mcp.title, "docs · search");
    assert_eq!(mcp.output, "Partial result\n\nError: Request timed out");
    assert_eq!(mcp.status, "failed");
    let reasoning = project(&json!({"id":"thought","type":"reasoning","summary":["Check dependencies", "Compare APIs"]}))
        .ok_or("reasoning missing")?;
    assert_eq!(reasoning.output, "Check dependencies\n\nCompare APIs");
    let patch = project(
        &json!({"id":"patch","type":"fileChange","status":"completed",
        "changes":[{"path":"src/main.rs","diff":"+hello"}]}),
    )
    .ok_or("patch missing")?;
    assert_eq!(patch.title, "File changes · 1 file");
    assert_eq!(patch.changes[0].diff, "+hello");
    let old: ToolItem =
        serde_json::from_value(json!({"id":"old","kind":"webSearch","title":"webSearch",
        "status":"","output":"","changes":[]}))?;
    assert!(old.input.is_none() && old.links.is_empty());
    Ok(())
}

#[test]
fn native_result_projection_bounds_text_and_omits_image_payloads()
-> Result<(), Box<dyn std::error::Error>> {
    let text = format!("{}文", "a".repeat(FUNCTION_OUTPUT_LIMIT - 1));
    let item = project(&json!({"id":"output","type":"functionCallOutput",
        "name":"report","output":text}))
    .ok_or("function output missing")?;
    assert_eq!(item.title, "report");
    assert_eq!(
        item.output,
        format!("{}\n\nOutput truncated.", &text[..text.len() - 3])
    );

    for image in [
        json!({"id":"file-call","type":"imageGeneration","status":"completed",
            "fileId":"file_private"}),
        json!({"id":"inline-call","type":"imageGeneration","status":"completed",
            "result":"media-payload"}),
        json!({"id":"redacted-call","type":"imageGeneration","status":"completed",
            "result":""}),
    ] {
        let item = project(&image).ok_or("image generation missing")?;
        assert_eq!(item.output, "Image preview unavailable.");
        assert!(item.links.is_empty());
    }
    let item = project(
        &json!({"id":"failed","type":"imageGeneration","status":"failed",
        "result":"","failure":null}),
    )
    .ok_or("image failure missing")?;
    assert_eq!(item.output, "Image generation failed.");
    Ok(())
}

#[test]
fn command_execution_projects_only_unambiguous_native_reads()
-> Result<(), Box<dyn std::error::Error>> {
    // The shell wrapper and action shape match a native app-server commandExecution notification.
    let action = json!({"type":"read","command":"cat fixture.txt","name":"fixture.txt","path":"/workspace/fixture.txt"});
    let second = json!({"type":"read","command":"sed -n '1p' another.txt","name":"another.txt","path":"/workspace/another.txt"});
    let mut command = json!({
        "type":"commandExecution", "id":"exec-fixture", "command":"/bin/zsh -lc 'cat fixture.txt'",
        "cwd":"/workspace", "exitCode":1, "status":"failed", "aggregatedOutput":"fixture error\n",
        "commandActions":[action.clone()]
    });
    let item = project(&command).ok_or("command missing")?;
    assert_eq!(item.title, "/bin/zsh -lc 'cat fixture.txt'");
    assert_eq!(item.kind, "commandExecution");
    assert_eq!(item.status, "failed");
    assert_eq!(item.output, "fixture error\n");
    assert_eq!(
        item.input.as_deref(),
        Some("/bin/zsh -lc 'cat fixture.txt'\n\nDirectory: /workspace\nExit code: 1")
    );
    assert_eq!(
        serde_json::to_value(item)?["read_files"],
        json!([{"name":"fixture.txt","path":"/workspace/fixture.txt"}])
    );

    command["commandActions"] = json!([action.clone(), second, action.clone()]);
    let item = project(&command).ok_or("command missing")?;
    assert_eq!(
        serde_json::to_value(item)?["read_files"],
        json!([
            {"name":"fixture.txt","path":"/workspace/fixture.txt"},
            {"name":"another.txt","path":"/workspace/another.txt"}
        ])
    );

    for actions in [
        Value::Null,
        json!([]),
        json!([{"type":"read","name":"fixture.txt"}]),
        json!([{"type":"read","name":"","path":"/workspace/fixture.txt"}]),
        json!([{"type":"unknown","command":"cat fixture.txt"}]),
        json!([action.clone(), {"type":"unknown","command":"touch another.txt"}]),
        json!([action, {"type":"listFiles","command":"ls","path":"/workspace"}]),
    ] {
        command["commandActions"] = actions;
        assert!(
            serde_json::to_value(project(&command))?
                .get("read_files")
                .is_none()
        );
    }
    let old: ToolItem = serde_json::from_value(json!({
        "id":"old","kind":"commandExecution","title":"cat fixture.txt",
        "status":"completed","output":"","changes":[]
    }))?;
    assert!(serde_json::to_value(old)?.get("read_files").is_none());
    Ok(())
}

#[test]
fn mailbox_wait_and_subagent_activity_do_not_conflate_tool_and_child_outcomes()
-> Result<(), Box<dyn std::error::Error>> {
    let activity = |kind| {
        project(&json!({"id":"call_1","type":"subAgentActivity","kind":kind,
            "agentThreadId":"child","agentPath":"/root/reviewer","model":"gpt-6.2-sol",
            "reasoningEffort":"medium"}))
        .ok_or("activity missing")
    };
    let started = activity("started")?;
    assert_eq!(started.title, "Subagent · /root/reviewer");
    assert_eq!(started.status, "started");
    assert_eq!(started.input.as_deref(), Some("gpt-6.2-sol · medium"));
    assert_eq!(activity("interacted")?.status, "interacted");
    assert_eq!(activity("interrupted")?.status, "interrupted");
    assert!(activity("interrupted")?.output_source.is_none());
    assert!(activity("unknown").is_err());

    for (status, output) in [
        ("inProgress", "Waiting for a subagent update."),
        (
            "completed",
            "This wait returned without an attached result.",
        ),
        ("interrupted", "This wait was interrupted."),
        ("failed", "This wait failed."),
        ("", "No wait result was reported."),
    ] {
        let wait = project(
            &json!({"id":"call_2","type":"collabAgentToolCall","tool":"wait",
            "status":status,"senderThreadId":"thread","receiverThreadIds":[],"agentsStates":{}}),
        )
        .ok_or("wait missing")?;
        assert_eq!(wait.kind, "subagentWait");
        assert_eq!(wait.status, status);
        assert_eq!(wait.output, output);
        assert!(wait.input.is_none());
    }
    Ok(())
}
