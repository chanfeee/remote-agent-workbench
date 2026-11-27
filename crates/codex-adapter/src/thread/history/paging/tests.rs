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
