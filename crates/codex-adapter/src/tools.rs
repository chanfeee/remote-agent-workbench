//! Presentation data shared by live tool notifications and native history.
use remote_codex_core::desktop::{FileChange, ToolItem, ToolLink, ToolOutputSource, ToolReadFile};
use serde_json::{Value, json};
use std::collections::HashSet;

pub fn project(value: &Value) -> Option<ToolItem> {
    let kind = value["type"].as_str()?;
    let mut item = ToolItem {
        id: text(value, "id").into(),
        kind: kind.into(),
        title: String::new(),
        read_files: Vec::new(),
        output: String::new(),
        output_source: None,
        status: text(value, "status").into(),
        changes: Vec::new(),
        input: None,
        links: Vec::new(),
    };
    let input = match kind {
        "commandExecution" => {
            item.title = text(value, "command").into();
            item.read_files = read_files(&value["commandActions"]);
            item.output = text(value, "aggregatedOutput").into();
            let mut input = item.title.clone();
            if let Some(cwd) = value["cwd"].as_str().filter(|s| !s.is_empty()) {
                input.push_str(&format!("\n\nDirectory: {cwd}"));
            }
            if let Some(code) = value["exitCode"].as_i64() {
                input.push_str(&format!("\nExit code: {code}"));
            }
            input
        }
        "fileChange" => {
            item.changes = array(&value["changes"])
                .map(|c| FileChange {
                    path: text(c, "path").into(),
                    diff: text(c, "diff").into(),
                })
                .collect();
            let count = item.changes.len();
            item.title = match count {
                0 => "File changes".into(),
                1 => "File changes · 1 file".into(),
                _ => format!("File changes · {count} files"),
            };
            String::new()
        }
        "enteredReviewMode" => {
            item.title = "Code review".into();
            item.output = text(value, "review").into();
            String::new()
        }
        "contextCompaction" => {
            item.title = "Context compaction".into();
            String::new()
        }
        "reasoning" => {
            item.title = "Reasoning summary".into();
            item.output = content(&value["summary"]);
            String::new()
        }
        "mcpToolCall" | "dynamicToolCall" => {
            let owner = text(
                value,
                if kind == "mcpToolCall" {
                    "server"
                } else {
                    "namespace"
                },
            );
            item.title = joined([owner.into(), text(value, "tool").into()], " · ");
            item.output = if kind == "mcpToolCall" {
                joined(
                    [
                        content(&value["result"]["content"]),
                        formatted(&value["result"]["structuredContent"]),
                    ],
                    "\n\n",
                )
            } else {
                content(&value["contentItems"])
            };
            if !value["error"].is_null() {
                let error = value["error"]["message"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| formatted(&value["error"]));
                item.output = joined([item.output, format!("Error: {error}")], "\n\n");
            }
            formatted(&value["arguments"])
        }
        "functionCallOutput" => {
            let name = text(value, "name");
            if item.id.is_empty() || name.trim().is_empty() {
                return None;
            }
            // Standalone output is already materialized when its lifecycle begins.
            item.title = joined([text(value, "namespace").into(), name.into()], " · ");
            let output = &value["output"];
            if function_output_parts(output)
                .try_fold(0_usize, |length, part| {
                    let length = length + part.len() + if length == 0 { 0 } else { 2 };
                    (length <= INLINE_FUNCTION_OUTPUT_BYTES).then_some(length)
                })
                .is_some()
            {
                item.output = function_output(output);
            }
            item.status = "completed".into();
            String::new()
        }
        "imageView" => {
            let path = text(value, "path");
            if item.id.is_empty() || path.trim().is_empty() {
                return None;
            }
            // The executor reports this item after reading the image. Its path is display text.
            item.title = "View image".into();
            item.status = "completed".into();
            path.into()
        }
        "imageGeneration" => {
            if item.id.is_empty() {
                return None;
            }
            image_generation(value, &mut item);
            String::new()
        }
        "webSearch" => web_search(value, &mut item),
        "collabAgentToolCall" => collab_agent(value, &mut item),
        "subAgentActivity" => subagent_activity(value, &mut item)?,
        _ => return None,
    };
    item.input = (!input.trim().is_empty()).then_some(input);
    Some(item)
}

const INLINE_FUNCTION_OUTPUT_BYTES: usize = 64 * 1024;

fn function_output_parts(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_str()
        .into_iter()
        .chain(array(value).filter_map(|part| match text(part, "type") {
            "input_text" => part["text"].as_str(),
            "input_image" => Some("Image result (preview unavailable)."),
            "input_audio" => Some("Audio result (preview unavailable)."),
            "encrypted_content" => Some("Encrypted result."),
            _ => None,
        }))
        .filter(|part| !part.trim().is_empty())
}

pub(crate) fn function_output(value: &Value) -> String {
    function_output_parts(value)
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn image_generation(value: &Value, item: &mut ToolItem) {
    item.title = "Generate image".into();
    if item.status == "in_progress" {
        item.status = "inProgress".into();
    }
    if text(&value["failure"], "type") == "usageLimitExceeded" {
        item.status = "failed".into();
        item.output = "Image generation usage limit reached.".into();
    } else if item.status == "failed" {
        item.output = "Image generation failed.".into();
    } else if let Some(path) = value["savedPath"].as_str().filter(|path| !path.is_empty()) {
        item.output = format!("Saved image at {path}");
    } else if item.status == "completed" {
        item.output = "Image preview unavailable.".into();
    }
}

fn read_files(actions: &Value) -> Vec<ToolReadFile> {
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for action in array(actions) {
        let name = text(action, "name");
        let path = text(action, "path");
        // A combined shell record is a read only when every native action identified a file.
        if action["type"] != "read" || name.trim().is_empty() || path.trim().is_empty() {
            return Vec::new();
        }
        if seen.insert(path) {
            files.push(ToolReadFile {
                name: name.into(),
                path: path.into(),
            });
        }
    }
    files
}

pub(crate) fn scoped_tool(
    value: &Value,
    thread: &str,
    turn: &str,
    complete: bool,
) -> Option<ToolItem> {
    let mut item = project(value)?;
    if item.kind == "functionCallOutput"
        && item.output.is_empty()
        && function_output_parts(&value["output"]).next().is_some()
    {
        if thread.is_empty() || turn.is_empty() {
            return None;
        }
        item.output_source = Some(ToolOutputSource {
            session: thread.into(),
            turn: turn.into(),
            item: item.id.clone(),
            cursor: None,
        });
    }
    scope_subagent(value, &mut item, thread, turn, complete);
    Some(item)
}

fn scope_subagent(value: &Value, item: &mut ToolItem, thread: &str, turn: &str, complete: bool) {
    if !matches!(item.kind.as_str(), "subAgentActivity" | "subagentWait")
        || thread.is_empty()
        || turn.is_empty()
    {
        return;
    }
    // Native tool IDs can recur. Reuse the scoped key for rows and output lookups.
    item.id = subagent_key(value, thread, turn, &item.kind);
    if item.kind == "subAgentActivity"
        && item.status == "completed"
        && complete
        && !text(value, "agentPath").is_empty()
    {
        item.output_source = Some(ToolOutputSource {
            session: thread.into(),
            turn: turn.into(),
            item: item.id.clone(),
            cursor: None,
        });
    }
}

pub(crate) fn subagent_key(value: &Value, thread: &str, turn: &str, kind: &str) -> String {
    format!(
        "collaboration:{}",
        json!([
            thread,
            turn,
            kind,
            value["id"],
            value["kind"],
            value["agentThreadId"],
            value["agentPath"]
        ])
    )
}

fn subagent_activity(value: &Value, item: &mut ToolItem) -> Option<String> {
    let child = text(value, "agentThreadId");
    if item.id.is_empty() || child.is_empty() {
        return None;
    }
    item.status = match text(value, "kind") {
        status @ ("started" | "interacted" | "interrupted" | "completed") => status.into(),
        _ => return None,
    };
    let path = text(value, "agentPath");
    item.title = format!("Subagent · {}", if path.is_empty() { child } else { path });
    Some(joined(
        [
            text(value, "model").into(),
            text(value, "reasoningEffort").into(),
        ],
        " · ",
    ))
}

fn collab_agent(value: &Value, item: &mut ToolItem) -> String {
    // The v2 wait listens to the mailbox and does not name a receiving agent.
    if text(value, "tool") == "wait"
        && value["receiverThreadIds"]
            .as_array()
            .is_some_and(Vec::is_empty)
        && value["agentsStates"]
            .as_object()
            .is_some_and(serde_json::Map::is_empty)
    {
        item.kind = "subagentWait".into();
        item.title = "Wait for subagents".into();
        item.output = match item.status.as_str() {
            "inProgress" => "Waiting for a subagent update.",
            "completed" => "This wait returned without an attached result.",
            "interrupted" => "This wait was interrupted.",
            "failed" => "This wait failed.",
            _ => "No wait result was reported.",
        }
        .into();
        return String::new();
    }

    let action = match text(value, "tool") {
        "spawnAgent" => "Spawn",
        "sendInput" => "Send input",
        "resumeAgent" => "Resume",
        "wait" => "Wait",
        "closeAgent" => "Close",
        "sendMessage" => "Send message",
        "followupTask" => "Follow-up task",
        "interruptAgent" => "Interrupt",
        "listAgents" => "List agents",
        other => other,
    };
    item.title = joined(["Subagent".into(), action.into()], " · ");
    item.output = joined(
        value["agentsStates"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(id, state)| {
                let status = match text(state, "status") {
                    "pendingInit" => "starting",
                    "notFound" => "not found",
                    status => status,
                };
                let heading = joined([id.clone(), status.into()], " · ");
                joined([heading, text(state, "message").into()], "\n")
            }),
        "\n\n",
    );
    let sender = text(value, "senderThreadId");
    let receivers: Vec<_> = array(&value["receiverThreadIds"])
        .filter_map(Value::as_str)
        .collect();
    joined(
        [
            text(value, "prompt").into(),
            if sender.is_empty() {
                String::new()
            } else {
                format!("From {sender}")
            },
            if receivers.is_empty() {
                String::new()
            } else {
                format!("To {}", receivers.join(", "))
            },
        ],
        "\n\n",
    )
}

fn web_search(value: &Value, item: &mut ToolItem) -> String {
    let action = &value["action"];
    let mut queries: Vec<&str> = array(&action["queries"])
        .filter_map(Value::as_str)
        .filter(|q| !q.trim().is_empty())
        .collect();
    if queries.is_empty() {
        let query = action["query"]
            .as_str()
            .filter(|q| !q.trim().is_empty())
            .unwrap_or_else(|| text(value, "query"));
        if !query.trim().is_empty() {
            queries.push(query);
        }
    }
    let (label, target, input) = match text(action, "type") {
        "openPage" => ("Open webpage", text(action, "url"), String::new()),
        "findInPage" => (
            "Find in page",
            text(action, "pattern"),
            text(action, "pattern").into(),
        ),
        _ => (
            "Search the web",
            queries.first().copied().unwrap_or_default(),
            queries.join("\n"),
        ),
    };
    item.title = joined([label.into(), target.into()], " · ");
    if let Some(link) = link(text(action, "url"), text(action, "url"), None) {
        item.links.push(link);
    }
    let mut other = Vec::new();
    for result in array(&value["results"]) {
        let url = text(result, "url");
        let title = result["title"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(url);
        let description = result["snippet"]
            .as_str()
            .or_else(|| result["description"].as_str());
        if let Some(link) = link(url, title, description) {
            item.links.push(link);
        } else {
            other.push(formatted(result));
        }
    }
    item.output = joined(other, "\n\n");
    // An incomplete open/find action can still include a useful native query.
    if input.is_empty() && item.links.is_empty() {
        queries.join("\n")
    } else {
        input
    }
}

fn link(url: &str, title: &str, description: Option<&str>) -> Option<ToolLink> {
    let parsed = url::Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    Some(ToolLink {
        title: title.into(),
        url: url.into(),
        description: description.filter(|s| !s.is_empty()).map(str::to_owned),
    })
}

fn content(value: &Value) -> String {
    joined(
        array(value).map(|part| {
            if let Some(text) = part.as_str().or_else(|| part["text"].as_str()) {
                return text.into();
            }
            match text(part, "type") {
                "image" | "inputImage" => "Image result (preview unavailable).".into(),
                "audio" | "inputAudio" => "Audio result (preview unavailable).".into(),
                "resource" => part["resource"]["text"]
                    .as_str()
                    .unwrap_or("Resource result (preview unavailable).")
                    .into(),
                _ => formatted(part),
            }
        }),
        "\n\n",
    )
}

fn array(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}
fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}
fn formatted(value: &Value) -> String {
    if value.is_null() {
        return String::new();
    }
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| serde_json::to_string_pretty(value).unwrap_or_default())
}
fn joined(parts: impl IntoIterator<Item = String>, separator: &str) -> String {
    parts
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join(separator)
}

#[cfg(test)]
mod tests;
