use super::*;
use std::future::ready;

fn bound() -> Result<SessionBinding, Fault> {
    Ok(SessionBinding {
        session: binding::session(&json!({"id":"thread"}), "/workspace")?,
        server_id: "server".into(),
        remote_identity: "remote".into(),
        environment_id: "environment".into(),
        codex_home: "/home".into(),
        codex_version: "test".into(),
        execution_mode: "sandboxed".into(),
        revision: 1,
    })
}

fn item(turn: &Value) -> Value {
    json!({"turnId":turn,"item":{"id":"item","type":"agentMessage","text":"hello"}})
}

#[tokio::test]
async fn large_function_result_keeps_the_complete_safe_output_behind_live_and_history_sources()
-> Result<(), Box<dyn std::error::Error>> {
    use remote_codex_core::session::SessionEvent;

    let bound = bound()?;
    let text = format!("{}文\nEND_OF_RESULT", "a".repeat(64 * 1024 - 1));
    let native = json!({"id":"result","type":"functionCallOutput","name":"report","output":[
        {"type":"input_text","text":text},
        {"type":"input_image","image_url":"data:image/png;base64,hidden-image"},
        {"type":"encrypted_content","encrypted_content":"hidden-encrypted"}
    ]});
    let entry = json!({"turnId":"turn","item":native});
    let event = json!({"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":native}});
    let Some(SessionEvent::ToolChanged { item: live, .. }) =
        crate::events::session_event(&event, "thread")
    else {
        return Err("missing live function result".into());
    };
    assert!(live.output.is_empty());
    let live_source = live.output_source.ok_or("missing live output source")?;
    assert_eq!(live_source.item, "result");

    let history = page(&bound, None, |method, _| {
        ready(Ok(match method {
            "thread/read" => json!({"thread":{"id":"thread"}}),
            "thread/turns/list" => json!({"data":[{"id":"turn","status":"completed"}]}),
            "thread/items/list" => json!({"data":[entry]}),
            _ => unreachable!(),
        }))
    })
    .await?;
    let tool = history.turns[0].items[0]
        .tool
        .as_ref()
        .ok_or("missing historical tool")?;
    let history_source = tool
        .output_source
        .as_ref()
        .ok_or("missing historical output source")?;
    assert!(tool.output.is_empty());
    assert_eq!(history_source, &live_source);

    for source in [&live_source, history_source] {
        let full = output(&bound, source, |method, params| {
            assert_eq!(method, "thread/items/list");
            assert_eq!(params["threadId"], "thread");
            assert_eq!(params["turnId"], "turn");
            ready(Ok(json!({"data":[entry]})))
        })
        .await?;
        assert_eq!(
            full,
            format!("{text}\n\nImage result (preview unavailable).\n\nEncrypted result.")
        );
    }
    Ok(())
}

#[tokio::test]
async fn sixteen_short_turns_take_two_turn_list_calls() -> Result<(), Box<dyn std::error::Error>> {
    let mut blocks = 0;
    let page = page(&bound()?, None, |method, params| {
        assert_eq!(params["threadId"], "thread");
        ready(Ok(match method {
            "thread/read" => json!({"thread":{"id":"thread"}}),
            "thread/turns/list" => {
                assert_eq!(params["limit"], 8);
                assert_eq!(params["cursor"], if blocks == 0 { Value::Null } else { json!("after-eight") });
                let turns: Vec<_> = (blocks * 8..(blocks + 1) * 8)
                    .map(|i| json!({"id":format!("turn-{i}")}))
                    .collect();
                blocks += 1;
                json!({"data":turns,"nextCursor":if blocks == 1 {"after-eight"} else {"after-sixteen"}})
            }
            "thread/items/list" => json!({"data":[item(&params["turnId"])]}),
            _ => unreachable!(),
        }))
    }).await?;
    assert_eq!(blocks, 2);
    assert_eq!(page.turns.len(), 16);
    for (i, turn) in page.turns.iter().enumerate() {
        assert_eq!(turn.id, format!("turn-{i}"));
        assert_eq!(turn.items.len(), 1);
    }
    let cursor: Value = serde_json::from_str(page.next_cursor.as_deref().ok_or("missing cursor")?)?;
    assert_eq!(cursor["turns"], "after-sixteen");
    Ok(())
}

#[tokio::test]
async fn continuation_reuses_the_pinned_turn_and_buffered_descriptors() -> Result<(), Fault> {
    let bound = bound()?;
    let first = page(&bound, None, |method, params| {
        ready(Ok(match method {
            "thread/read" => json!({"thread":{"id":"thread"}}),
            "thread/turns/list" => json!({"data":[{"id":"newer"},{"id":"older"}]}),
            "thread/items/list" => {
                assert_eq!(params["turnId"], "newer");
                json!({"data":[item(&params["turnId"])],"nextCursor":"older-items"})
            }
            _ => unreachable!(),
        }))
    })
    .await?;
    assert!(first.turns[0].items_before);
    let second = page(&bound, first.next_cursor.as_deref(), |method, params| {
        ready(Ok(match method {
            "thread/read" => json!({"thread":{"id":"thread"}}),
            "thread/items/list" => {
                if params["turnId"] == "newer" {
                    assert_eq!(params["cursor"], "older-items");
                } else {
                    assert_eq!(params["turnId"], "older");
                    assert_eq!(params["cursor"], Value::Null);
                }
                json!({"data":[item(&params["turnId"])]})
            }
            _ => return ready(Err(Fault::new("UNEXPECTED_RPC", method))),
        }))
    })
    .await?;
    assert_eq!(
        second
            .turns
            .iter()
            .map(|turn| turn.id.as_str())
            .collect::<Vec<_>>(),
        ["newer", "older"]
    );
    assert!(second.next_cursor.is_none());
    Ok(())
}

#[tokio::test]
async fn rejects_wrong_thread_metadata_and_invalid_pinned_turns() -> Result<(), Fault> {
    let bound = bound()?;
    let wrong = page(&bound, None, |method, _| {
        assert_eq!(method, "thread/read");
        ready(Ok(json!({"thread":{"id":"other"}})))
    })
    .await;
    assert!(
        matches!(&wrong, Err(error) if error.code == "INVALID_NATIVE_THREAD"),
        "{wrong:?}"
    );

    for turn in [
        json!({}),
        json!({"id":""}),
        json!({"id":"turn","threadId":"other"}),
    ] {
        let cursor =
            json!({"version":1,"thread":"thread","items":"item-page","turn":turn}).to_string();
        let result = page(&bound, Some(&cursor), |method, _| {
            ready(Err(Fault::new("UNEXPECTED_RPC", method)))
        })
        .await;
        assert!(
            matches!(&result, Err(error) if error.code == "INVALID_NATIVE_HISTORY"),
            "{result:?}"
        );
    }
    let cursor =
        json!({"version":1,"thread":"thread","items":"item-page","turn":{"id":"turn"}}).to_string();
    let page = page(&bound, Some(&cursor), |method, params| {
        ready(Ok(match method {
            "thread/read" => json!({"thread":{"id":"thread"}}),
            "thread/items/list" => {
                assert_eq!(params["turnId"], "turn");
                assert_eq!(params["cursor"], "item-page");
                json!({"data":[]})
            }
            _ => return ready(Err(Fault::new("UNEXPECTED_RPC", method))),
        }))
    })
    .await?;
    assert_eq!(page.turns[0].id, "turn");
    Ok(())
}

#[tokio::test]
async fn rejects_turn_and_item_cursor_cycles() -> Result<(), Fault> {
    let bound = bound()?;
    let bad_turns = page(&bound, None, |method, params| {
        ready(Ok(match method {
            "thread/read" => json!({"thread":{"id":"thread"}}),
            "thread/turns/list" => {
                let next = if params["cursor"] == "a" { "b" } else { "a" };
                json!({"data":[{"id":next}],"nextCursor":next})
            }
            "thread/items/list" => json!({"data":[]}),
            _ => unreachable!(),
        }))
    })
    .await;
    assert!(
        matches!(&bad_turns, Err(error) if error.code == "INVALID_NATIVE_HISTORY"),
        "{bad_turns:?}"
    );

    let source = ToolOutputSource {
        session: "thread".into(),
        turn: "turn".into(),
        cursor: Some("a".into()),
        item: "unavailable".into(),
    };
    let bad_items = output(&bound, &source, |_, params| {
        let next = if params["cursor"] == "a" { "b" } else { "a" };
        ready(Ok(
            json!({"data":[item(&params["turnId"])],"nextCursor":next}),
        ))
    })
    .await;
    assert!(
        matches!(&bad_items, Err(error) if error.code == "INVALID_NATIVE_HISTORY"),
        "{bad_items:?}"
    );
    Ok(())
}

#[tokio::test]
async fn mailbox_activity_has_scoped_cards_and_a_lazy_result_in_live_and_history()
-> Result<(), Box<dyn std::error::Error>> {
    use remote_codex_core::session::SessionEvent;

    let bound = bound()?;
    let id = "subagent-completed-01a230c4-354b-7570-960e-a35017f60ed7";
    let activity = json!({"id":id,"type":"subAgentActivity","kind":"completed",
        "agentThreadId":"child","agentPath":"/root/reviewer"});
    let wait = json!({"id":"call_2","type":"collabAgentToolCall","tool":"wait",
        "status":"completed","senderThreadId":"thread","receiverThreadIds":[],"agentsStates":{}});
    let mut calls = Vec::new();
    let page = page(&bound, None, |method, _| {
        calls.push(method);
        ready(Ok(match method {
            "thread/read" => json!({"thread":{"id":"thread"}}),
            "thread/turns/list" => json!({"data":[{"id":"turn","status":"completed"}]}),
            "thread/items/list" => json!({"data":[
                {"turnId":"turn","item":wait},
                {"turnId":"turn","item":activity}
            ]}),
            _ => unreachable!(),
        }))
    })
    .await?;
    assert_eq!(
        calls,
        ["thread/read", "thread/turns/list", "thread/items/list"]
    );
    let history = &page.turns[0].items[0];
    let tool = history
        .tool
        .as_ref()
        .ok_or("missing completed subagent in history")?;
    assert_eq!(history.id, tool.id);
    assert_eq!(tool.title, "Subagent · /root/reviewer");
    assert_eq!(tool.status, "completed");
    assert_eq!(
        tool.output_source
            .as_ref()
            .ok_or("missing result source")?
            .item,
        tool.id
    );

    let event = |thread, turn, item: &Value| {
        json!({"method":"item/completed",
        "params":{"threadId":thread,"turnId":turn,"item":item}})
    };
    let Some(SessionEvent::ToolChanged { item: live, .. }) =
        crate::events::session_event(&event("thread", "turn", &activity), "thread")
    else {
        return Err("missing live activity".into());
    };
    assert_eq!(serde_json::to_value(tool)?, serde_json::to_value(&live)?);
    let Some(SessionEvent::ToolChanged { item: retry, .. }) =
        crate::events::session_event(&event("thread", "next", &activity), "thread")
    else {
        return Err("missing next turn's activity".into());
    };
    assert_ne!(live.id, retry.id);
    assert!(crate::events::session_event(&event("other", "turn", &activity), "thread").is_none());

    let wait = page.turns[0].items[1].tool.as_ref().ok_or("missing wait")?;
    assert_eq!(wait.kind, "subagentWait");
    assert_eq!(wait.status, "completed");
    assert_eq!(
        wait.output,
        "This wait returned without an attached result."
    );
    assert!(wait.output_source.is_none());
    Ok(())
}

#[tokio::test]
async fn mailbox_result_checks_native_ancestry_and_unique_completion()
-> Result<(), Box<dyn std::error::Error>> {
    let bound = bound()?;
    let activity = |id, child, path, kind| {
        json!({"turnId":"root-turn","item":{
            "type":"subAgentActivity","kind":kind,"agentThreadId":child,"agentPath":path,"id":id
        }})
    };
    let expected_activity = activity("opaque-id", "child-1", "/root/reviewer", "completed");
    let source = ToolOutputSource {
        session: "thread".into(),
        turn: "root-turn".into(),
        cursor: None,
        item: crate::tools::subagent_key(
            &expected_activity["item"],
            "thread",
            "root-turn",
            "subAgentActivity",
        ),
    };
    for (
        ancestry_parent,
        ancestry_path,
        repeated_activity,
        child_root,
        second_turn,
        status,
        expected,
    ) in [
        (
            "thread",
            "/root/reviewer",
            false,
            "root-turn",
            false,
            "completed",
            "Child summary",
        ),
        (
            "someone-else",
            "/root/reviewer",
            false,
            "root-turn",
            false,
            "completed",
            "",
        ),
        (
            "thread",
            "/root/previous",
            false,
            "root-turn",
            false,
            "completed",
            "",
        ),
        (
            "thread",
            "/root/reviewer",
            true,
            "root-turn",
            false,
            "completed",
            "",
        ),
        (
            "thread",
            "/root/reviewer",
            false,
            "other-root",
            false,
            "completed",
            "",
        ),
        (
            "thread",
            "/root/reviewer",
            false,
            "root-turn",
            true,
            "completed",
            "",
        ),
        (
            "thread",
            "/root/reviewer",
            false,
            "root-turn",
            false,
            "interrupted",
            "",
        ),
    ] {
        let mut parent_pages = 0;
        let mut child_reads = 0;
        let result = output(&bound, &source, |method, params| {
            ready(Ok(match method {
                "thread/items/list" => {
                    assert_eq!(params["threadId"], "thread");
                    assert_eq!(params["turnId"], "root-turn");
                    parent_pages += 1;
                    if params["cursor"] == "older" {
                        let older = if repeated_activity {
                            activity("previous", "child-1", "/root/reviewer", "completed")
                        } else {
                            activity("previous", "child-1", "/root/reviewer", "interrupted")
                        };
                        json!({"data":[older]})
                    } else {
                        // Another child completing in parallel must not affect
                        // the selected child's result or contribute its text.
                        json!({"data":[
                            activity("opaque-id", "child-2", "/root/helper", "completed"),
                            expected_activity
                        ],"nextCursor":"older"})
                    }
                }
                "thread/read" => {
                    assert_eq!(params["threadId"], "child-1");
                    json!({"thread":{"id":"child-1","parentThreadId":"thread","source":{"subAgent":{
                        "thread_spawn":{"parent_thread_id":ancestry_parent,"agent_path":ancestry_path}
                    }}}})
                }
                "thread/turns/list" => {
                    assert_eq!(params["threadId"], "child-1");
                    child_reads += 1;
                    if params["cursor"] == "previous" {
                        json!({"data":[{"id":"earlier","status":"completed","rootTurnId":
                            if second_turn { "root-turn" } else { "previous-root" },
                            "items":[{"type":"agentMessage","text":"Other turn's text"}]}]})
                    } else {
                        json!({"data":[{"id":"child-turn","status":status,"rootTurnId":child_root,"items":[
                            {"type":"agentMessage","phase":"commentary","text":"Working on it"},
                            {"type":"agentMessage","phase":null,"text":"Child summary"}
                        ]}],"nextCursor":"previous"})
                    }
                }
                _ => unreachable!(),
            }))
        })
        .await?;
        assert_eq!(result, expected);
        if ancestry_parent != "thread" || ancestry_path != "/root/reviewer" {
            assert_eq!((parent_pages, child_reads), (1, 0));
        } else if repeated_activity {
            assert_eq!(child_reads, 0);
        }
    }
    Ok(())
}
