//! Resolve a parent activity to a saved child result using native thread ancestry.
use super::{CursorProgress, ITEM_LIMIT, OUTPUT_PAGE_LIMIT, TURN_BLOCK, data, invalid};
use remote_codex_core::desktop::ToolOutputSource;
use remote_codex_protocol::Fault;
use serde_json::{Value, json};
use std::future::Future;

pub(super) async fn output<F: Future<Output = Result<Value, Fault>>>(
    source: &ToolOutputSource,
    activity: &Value,
    call: &mut impl FnMut(&'static str, Value) -> F,
) -> Result<String, Fault> {
    let (Some(child), Some(path)) = (
        activity["agentThreadId"].as_str(),
        activity["agentPath"].as_str(),
    ) else {
        return Ok(String::new());
    };
    if activity["kind"] != "completed"
        || child.is_empty()
        || path.is_empty()
        || child == source.session
    {
        return Ok(String::new());
    }

    let metadata = call(
        "thread/read",
        json!({"threadId":child,"includeTurns":false}),
    )
    .await?;
    let thread = &metadata["thread"];
    let ancestry = &thread["source"]["subAgent"]["thread_spawn"];
    if thread["id"] != child
        || thread
            .get("parentThreadId")
            .is_some_and(|parent| parent != &source.session)
        || ancestry["parent_thread_id"] != source.session
        || ancestry["agent_path"] != path
    {
        return Ok(String::new());
    }

    // Native activity IDs are opaque. Repeated completions for the same child and
    // root turn leave no safe way to assign the individual child turns to rows.
    if !unique_activity(source, &activity["id"], child, path, call).await? {
        return Ok(String::new());
    }

    let mut cursor = None;
    let mut seen = CursorProgress::new(None);
    let mut result = None;
    for _ in 0..OUTPUT_PAGE_LIMIT {
        let response = call(
            "thread/turns/list",
            json!({
                "threadId":child,"cursor":cursor,"itemsView":"summary","limit":TURN_BLOCK,"sortDirection":"desc"
            }),
        )
        .await?;
        let turns = data(&response)?;
        if turns.len() > TURN_BLOCK {
            return Err(invalid());
        }
        for turn in turns {
            super::turn_id(turn, child)?;
            if turn["rootTurnId"] != source.turn || turn["status"] != "completed" {
                continue;
            }
            if result.is_some() {
                return Ok(String::new());
            }
            result = Some(final_text(turn));
        }
        cursor = seen.advance(&response["nextCursor"], turns.len())?;
        if cursor.is_none() {
            return Ok(result.unwrap_or_default());
        }
    }
    // A bounded scan which cannot establish uniqueness withholds the result.
    Ok(String::new())
}

async fn unique_activity<F: Future<Output = Result<Value, Fault>>>(
    source: &ToolOutputSource,
    activity_id: &Value,
    child: &str,
    path: &str,
    call: &mut impl FnMut(&'static str, Value) -> F,
) -> Result<bool, Fault> {
    let mut cursor = None;
    let mut seen = CursorProgress::new(None);
    let mut found = false;
    for _ in 0..OUTPUT_PAGE_LIMIT {
        let response = call(
            "thread/items/list",
            json!({
                "threadId":source.session,"turnId":source.turn,"cursor":cursor,
                "limit":ITEM_LIMIT,"sortDirection":"desc"
            }),
        )
        .await?;
        let entries = data(&response)?;
        if entries.len() > ITEM_LIMIT {
            return Err(invalid());
        }
        for entry in entries {
            if entry["turnId"] != source.turn {
                return Err(invalid());
            }
            let item = &entry["item"];
            if item["type"] == "subAgentActivity"
                && item["kind"] == "completed"
                && item["agentThreadId"] == child
            {
                if found || &item["id"] != activity_id || item["agentPath"] != path {
                    return Ok(false);
                }
                found = true;
            }
        }
        cursor = seen.advance(&response["nextCursor"], entries.len())?;
        if cursor.is_none() {
            return Ok(found);
        }
    }
    Ok(false)
}

fn final_text(turn: &Value) -> String {
    let Some(items) = turn["items"].as_array() else {
        return String::new();
    };
    let messages = || {
        items
            .iter()
            .rev()
            .filter(|item| item["type"] == "agentMessage")
    };
    // Some providers omit phase. A completed child turn can still have
    // phase-less final text. Explicit commentary and partial answers are omitted.
    messages()
        .find(|item| item["phase"] == "final_answer")
        .or_else(|| messages().find(|item| item["phase"].is_null()))
        .and_then(|item| item["text"].as_str())
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_default()
        .into()
}
