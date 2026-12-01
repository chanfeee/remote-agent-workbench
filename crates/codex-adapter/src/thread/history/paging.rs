mod subagent;

use super::{SessionBinding, binding, turn};
use remote_codex_core::{desktop::ToolOutputSource, session::HistoryPage};
use remote_codex_protocol::Fault;
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    future::Future,
};

const ITEM_LIMIT: usize = 16;
const TURN_BLOCK: usize = 8;
const TURN_LIMIT: usize = 20;
const OUTPUT_PAGE_LIMIT: usize = 16;

#[derive(Default)]
struct Position {
    turns: Option<String>,
    items: Option<String>,
    turn: Option<Value>,
    buffered: VecDeque<Value>,
}

impl Position {
    fn decode(cursor: &str, thread: &str) -> Result<Self, Fault> {
        let mut value: Value = serde_json::from_str(cursor).map_err(|_| invalid())?;
        if !matches!(value["version"].as_u64(), Some(1 | 2)) || value["thread"] != thread {
            return Err(invalid());
        }
        let turns = native_cursor(&value["turns"])?;
        let items = native_cursor(&value["items"])?;
        let turn = match value["turn"].take() {
            Value::Null if items.is_none() => None,
            turn if items.is_some() => {
                turn_id(&turn, thread)?;
                Some(turn)
            }
            _ => return Err(invalid()),
        };
        let buffered = if value["version"] == 2 {
            let Value::Array(buffered) = value["buffered"].take() else {
                return Err(invalid());
            };
            if buffered.len() >= TURN_BLOCK {
                return Err(invalid());
            }
            let mut ids = HashSet::new();
            if let Some(turn) = &turn {
                ids.insert(turn_id(turn, thread)?);
            }
            for turn in &buffered {
                if !ids.insert(turn_id(turn, thread)?) {
                    return Err(invalid());
                }
            }
            VecDeque::from(buffered)
        } else {
            VecDeque::new()
        };
        if turns.is_none() && turn.is_none() && buffered.is_empty() {
            return Err(invalid());
        }
        Ok(Self {
            turns,
            items,
            turn,
            buffered,
        })
    }

    fn continuation(&self, thread: &str) -> Option<String> {
        if self.turn.is_none() && self.turns.is_none() && self.buffered.is_empty() {
            return None;
        }
        Some(
            json!({
                "version":2,"thread":thread,"turns":self.turns,"items":self.items,
                "turn":self.turn,"buffered":self.buffered
            })
            .to_string(),
        )
    }
}

pub(super) async fn page<F: Future<Output = Result<Value, Fault>>>(
    bound: &SessionBinding,
    cursor: Option<&str>,
    mut call: impl FnMut(&'static str, Value) -> F,
) -> Result<HistoryPage, Fault> {
    let thread = &bound.session.id;
    let mut position = match cursor {
        Some(cursor) => Position::decode(cursor, thread)?,
        None => Position::default(),
    };
    let summary = call(
        "thread/read",
        json!({"threadId":thread,"includeTurns":false}),
    )
    .await?;
    let mut page = HistoryPage {
        session: binding::session_for(&summary["thread"], thread, &bound.session.cwd)?,
        turns: Vec::new(),
        next_cursor: None,
    };
    let mut seen_turns = CursorProgress::new(position.turns.as_deref());
    let mut count = 0;
    while count < ITEM_LIMIT && page.turns.len() < TURN_LIMIT {
        let metadata = if let Some(turn) = position.turn.take() {
            turn
        } else {
            if position.buffered.is_empty() {
                let block = call(
                    "thread/turns/list",
                    json!({
                        "threadId":thread,"cursor":position.turns,
                        "itemsView":"notLoaded","limit":TURN_BLOCK,"sortDirection":"desc"
                    }),
                )
                .await?;
                let turns = data(&block)?;
                position.turns = seen_turns.advance(&block["nextCursor"], turns.len())?;
                if turns.len() > TURN_BLOCK {
                    return Err(invalid());
                }
                let mut ids = HashSet::new();
                for turn in turns {
                    if !ids.insert(turn_id(turn, thread)?) {
                        return Err(invalid());
                    }
                }
                position.buffered.extend(turns.iter().cloned());
            }
            let Some(turn) = position.buffered.pop_front() else {
                break;
            };
            turn
        };
        let id = turn_id(&metadata, thread)?;
        let source_cursor = position.items.take();
        let mut items = call(
            "thread/items/list",
            json!({
                "threadId":thread,"turnId":id,"cursor":source_cursor,
                "limit":ITEM_LIMIT-count,"sortDirection":"desc"
            }),
        )
        .await?;
        let entries = items["data"].as_array_mut().ok_or_else(invalid)?;
        if entries.len() > ITEM_LIMIT - count {
            return Err(invalid());
        }
        let mut values = Vec::with_capacity(entries.len());
        for entry in entries.iter_mut().rev() {
            if entry["turnId"] != id || !entry["item"].is_object() {
                return Err(invalid());
            }
            values.push(entry["item"].take());
        }
        count += values.len();
        position.items = CursorProgress::new(source_cursor.as_deref())
            .advance(&items["nextCursor"], values.len())?;
        let mut raw = metadata;
        raw["items"] = Value::Array(values);
        let mut projected = turn(&raw, thread);
        projected.items_before = position.items.is_some();
        for item in &mut projected.items {
            let Some(tool) = &mut item.tool else { continue };
            if let Some(source) = &mut tool.output_source {
                source.cursor.clone_from(&source_cursor);
            } else if !tool.output.is_empty()
                && tool.status != "inProgress"
                && tool.kind != "subagentWait"
            {
                tool.output = String::new();
                tool.output_source = Some(ToolOutputSource {
                    session: thread.clone(),
                    turn: projected.id.clone(),
                    cursor: source_cursor.clone(),
                    item: item.id.clone(),
                });
            }
        }
        page.turns.push(projected);
        if position.items.is_some() {
            // Pin this turn and keep the rest of its fetched block for the continuation.
            raw.as_object_mut().ok_or_else(invalid)?.remove("items");
            position.turn = Some(raw);
            break;
        }
        if position.turns.is_none() && position.buffered.is_empty() {
            break;
        }
    }
    page.next_cursor = position.continuation(thread);
    Ok(page)
}

pub(super) async fn output<F: Future<Output = Result<Value, Fault>>>(
    bound: &SessionBinding,
    source: &ToolOutputSource,
    mut call: impl FnMut(&'static str, Value) -> F,
) -> Result<String, Fault> {
    if source.session != bound.session.id || source.turn.is_empty() || source.item.is_empty() {
        return Err(invalid());
    }
    let mut cursor = source.cursor.clone();
    let mut seen = CursorProgress::new(cursor.as_deref());
    for _ in 0..OUTPUT_PAGE_LIMIT {
        let response = call(
            "thread/items/list",
            json!({
                "threadId":bound.session.id,"turnId":source.turn,"cursor":cursor,
                "limit":ITEM_LIMIT,"sortDirection":"desc"
            }),
        )
        .await?;
        let entries = data(&response)?;
        let next = seen.advance(&response["nextCursor"], entries.len())?;
        if let Some(item) = entries
            .iter()
            .find(|entry| {
                if entry["turnId"] != source.turn {
                    return false;
                }
                let item = &entry["item"];
                if item["type"] == "subAgentActivity" {
                    crate::tools::subagent_key(
                        item,
                        &source.session,
                        &source.turn,
                        "subAgentActivity",
                    ) == source.item
                } else {
                    item["id"] == source.item
                }
            })
            .map(|entry| &entry["item"])
            && let Some(tool) = crate::desktop::tool(item)
        {
            if tool.kind == "subAgentActivity" {
                return subagent::output(source, item, &mut call).await;
            }
            if tool.kind == "functionCallOutput" && tool.output.is_empty() {
                return Ok(crate::tools::function_output(&item["output"]));
            }
            return Ok(tool.output);
        }
        // New items can push a result further back after its heading was displayed.
        if next.is_none() {
            break;
        }
        cursor = next;
    }
    Err(Fault::new(
        "HISTORY_ITEM_UNAVAILABLE",
        "This tool result could not be found. Reload the conversation.",
    ))
}

struct CursorProgress(HashSet<String>);

impl CursorProgress {
    fn new(cursor: Option<&str>) -> Self {
        Self(cursor.into_iter().map(str::to_owned).collect())
    }

    fn advance(&mut self, next: &Value, count: usize) -> Result<Option<String>, Fault> {
        let next = native_cursor(next)?;
        if let Some(cursor) = &next
            && (count == 0 || !self.0.insert(cursor.clone()))
        {
            return Err(invalid());
        }
        Ok(next)
    }
}

fn native_cursor(value: &Value) -> Result<Option<String>, Fault> {
    match value {
        Value::Null => Ok(None),
        Value::String(value) if !value.is_empty() => Ok(Some(value.clone())),
        _ => Err(invalid()),
    }
}

fn turn_id<'a>(turn: &'a Value, thread: &str) -> Result<&'a str, Fault> {
    if !turn.is_object() || turn.get("threadId").is_some_and(|id| id != thread) {
        return Err(invalid());
    }
    turn["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(invalid)
}

fn data(value: &Value) -> Result<&[Value], Fault> {
    value["data"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(invalid)
}

fn invalid() -> Fault {
    Fault::new(
        "INVALID_NATIVE_HISTORY",
        "History pagination is invalid or stale. Reload the conversation.",
    )
}

#[cfg(test)]
mod tests;
