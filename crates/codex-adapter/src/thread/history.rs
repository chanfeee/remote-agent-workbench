mod paging;
use paging::{output, page};

use super::{Codex, binding};
use remote_codex_core::{
    desktop::ToolOutputSource,
    session::{HistoryItem, HistoryPage, HistoryTurn, SessionBinding},
};
use remote_codex_protocol::Fault;
use serde_json::{Value, json};
use std::path::Path;

pub async fn update(
    program: &crate::program::Launch,
    bound: &SessionBinding,
    name: Option<&str>,
    archived: Option<bool>,
) -> Result<(), Fault> {
    let codex = Codex::start(program, Path::new(&bound.codex_home)).await?;
    let result = async {
        if let Some(name) = name {
            codex
                .engine
                .call(
                    "thread/name/set",
                    json!({"threadId":bound.session.id,"name":name}),
                )
                .await?;
        }
        if let Some(archived) = archived {
            codex
                .engine
                .call(
                    if archived {
                        "thread/archive"
                    } else {
                        "thread/unarchive"
                    },
                    json!({"threadId":bound.session.id}),
                )
                .await?;
        }
        Ok(())
    }
    .await;
    codex.shutdown().await;
    result
}

pub async fn read(
    program: &crate::program::Launch,
    bound: &SessionBinding,
    cursor: Option<&str>,
) -> Result<HistoryPage, Fault> {
    let codex = Codex::start(program, Path::new(&bound.codex_home)).await?;
    let result = codex.history_page(bound, cursor).await;
    codex.shutdown().await;
    result
}

pub async fn read_output(
    program: &crate::program::Launch,
    bound: &SessionBinding,
    source: &ToolOutputSource,
) -> Result<String, Fault> {
    let codex = Codex::start(program, Path::new(&bound.codex_home)).await?;
    let result = codex.tool_output(bound, source).await;
    codex.shutdown().await;
    result
}

impl Codex {
    async fn history_page(
        &self,
        bound: &SessionBinding,
        cursor: Option<&str>,
    ) -> Result<HistoryPage, Fault> {
        page(bound, cursor, |method, params| {
            self.engine.call(method, params)
        })
        .await
    }

    async fn tool_output(
        &self,
        bound: &SessionBinding,
        source: &ToolOutputSource,
    ) -> Result<String, Fault> {
        output(bound, source, |method, params| {
            self.engine.call(method, params)
        })
        .await
    }
}

fn turn(value: &Value, thread: &str) -> HistoryTurn {
    let turn_id = text(value, "id");
    HistoryTurn {
        id: turn_id.clone(),
        status: text(value, "status"),
        timing: crate::status::timing(value),
        items_before: false,
        items: value["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| {
                let tool = crate::desktop::tool(item).map(|mut tool| {
                    if tool.status.is_empty()
                        && tool.kind != "subagentWait"
                        && value["status"] == "completed"
                    {
                        tool.status = "completed".into();
                    }
                    crate::tools::scope_subagent(item, &mut tool, thread, &turn_id, true);
                    tool
                });
                HistoryItem {
                    id: tool
                        .as_ref()
                        .map_or_else(|| text(item, "id"), |tool| tool.id.clone()),
                    client_id: item["clientId"].as_str().map(str::to_owned),
                    sent_at: None,
                    phase: item["phase"].as_str().map(str::to_owned),
                    kind: text(item, "type"),
                    text: if tool.is_some() {
                        String::new()
                    } else {
                        item_text(item)
                    },
                    delivery: item["delivery"].as_str().map(str::to_owned),
                    questions: questions(item),
                    tool,
                }
            })
            .collect(),
    }
}

pub(crate) fn item_text(item: &Value) -> String {
    if let Some(value) = item["text"].as_str() {
        return value.into();
    }
    for field in ["content", "summary"] {
        if let Some(parts) = item[field].as_array() {
            return parts
                .iter()
                .enumerate()
                .filter_map(|(index, part)| {
                    let text = part.as_str().or_else(|| part["text"].as_str())?;
                    // The second text item carries resolved reference contents to Codex.
                    // The first text item is the message the user actually composed.
                    if item["type"] == "userMessage"
                        && index > 0
                        && text
                            .strip_prefix(super::action::REFERENCE_CONTEXT_LABEL)
                            .is_some_and(|body| serde_json::from_str::<Vec<Value>>(body).is_ok())
                    {
                        return None;
                    }
                    Some(text)
                })
                .collect::<Vec<_>>()
                .join("\n");
        }
    }
    String::new()
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().into()
}

pub(crate) fn questions(item: &Value) -> Vec<remote_codex_core::session::AsyncQuestion> {
    item["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|question| {
            Some(remote_codex_core::session::AsyncQuestion {
                title: question["title"].as_str()?.into(),
                options: question["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
            })
        })
        .collect()
}

impl super::Thread {
    pub async fn history(&self, cursor: Option<&str>) -> Result<HistoryPage, Fault> {
        self.codex.history_page(&self.binding, cursor).await
    }

    pub async fn tool_output(&self, source: &ToolOutputSource) -> Result<String, Fault> {
        self.codex.tool_output(&self.binding, source).await
    }

    pub async fn revert(&self, before_turn: &str) -> Result<Value, Fault> {
        self.codex
            .engine
            .call(
                "thread/revert",
                json!({
                    "threadId": self.binding.session.id, "beforeTurnId": before_turn
                }),
            )
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use remote_codex_core::session::SessionEvent;

    #[test]
    fn native_result_items_keep_their_id_and_safe_details_in_live_and_history()
    -> Result<(), Box<dyn std::error::Error>> {
        let items = [
            json!({"id":"standalone","type":"functionCallOutput","namespace":"fixture",
                "name":"report","output":[{"type":"input_text","text":"Partial report"},
                    {"type":"input_image","image_url":"data:image/png;base64,media-payload"},
                    {"type":"input_audio","audio_url":"https://example.test/media-payload"},
                    {"type":"encrypted_content","encrypted_content":"encrypted-payload"}]}),
            json!({"id":"dynamic","type":"dynamicToolCall","namespace":"fixture",
                "tool":"report","arguments":{},"status":"completed","success":true,
                "contentItems":[{"type":"inputText","text":"Invoked report"}]}),
            json!({"id":"view-call","type":"imageView","path":"/executor/work/input.png"}),
            json!({"id":"saved-call","type":"imageGeneration","status":"completed",
                "savedPath":"/executor/work/result.png","result":"media-payload"}),
            json!({"id":"image-call","type":"imageGeneration","status":"failed","result":"",
                "failure":{"type":"usageLimitExceeded","limitId":"image_gen","resetsAt":null}}),
        ];
        let history = turn(
            &json!({"id":"turn","status":"failed","items":items}),
            "thread",
        );
        assert_eq!(history.items.len(), items.len());
        let mut live_items = Vec::new();
        for (expected, persisted) in items.iter().zip(&history.items) {
            let event = crate::events::public_event(&json!({"method":"item/completed",
                "params":{"threadId":"thread","turnId":"turn","item":expected}}))
            .ok_or("native result missing")?;
            let SessionEvent::ToolChanged {
                item: live,
                turn_id,
            } = event
            else {
                return Err("expected native tool event".into());
            };
            assert_eq!(turn_id, "turn");
            assert_eq!(expected["id"].as_str(), Some(live.id.as_str()));
            assert_eq!(persisted.id, live.id);
            assert_eq!(
                serde_json::to_value(&persisted.tool)?,
                serde_json::to_value(&live)?
            );
            assert!(live.links.is_empty() && live.read_files.is_empty());
            live_items.push(live);
        }
        assert_eq!(live_items[0].title, live_items[1].title);
        assert_ne!(live_items[0].id, live_items[1].id);
        assert_eq!(
            live_items[0].output,
            concat!(
                "Partial report\n\nImage result (preview unavailable).\n\n",
                "Audio result (preview unavailable).\n\nEncrypted result."
            )
        );
        assert_eq!(live_items[1].output, "Invoked report");
        assert_eq!(
            live_items[2].input.as_deref(),
            Some("/executor/work/input.png")
        );
        assert_eq!(
            live_items[3].output,
            "Saved image at /executor/work/result.png"
        );
        assert_eq!(live_items[4].status, "failed");
        assert_eq!(
            live_items[4].output,
            "Image generation usage limit reached."
        );

        let started = json!({"id":"image-call","type":"imageGeneration",
            "status":"in_progress","result":""});
        let event = crate::events::public_event(&json!({"method":"item/started",
            "params":{"threadId":"thread","turnId":"turn","item":started}}))
        .ok_or("image generation start missing")?;
        let SessionEvent::ToolChanged { item: live, .. } = event else {
            return Err("expected native tool event".into());
        };
        assert_eq!(live.id, live_items[4].id);
        assert_eq!(live.status, "inProgress");
        assert!(live.output.is_empty());
        Ok(())
    }

    #[test]
    fn tool_details_and_completion_survive_live_and_history_projection()
    -> Result<(), Box<dyn std::error::Error>> {
        let item = json!({"id":"search","type":"webSearch","query":"Rust async",
            "action":{"type":"search","queries":["Rust async"]},
            "results":[{"title":"Rust","url":"https://www.rust-lang.org/"}]});
        for (method, expected) in [
            ("item/started", "inProgress"),
            ("item/completed", "completed"),
        ] {
            let event = crate::events::public_event(&json!({"method":method,
                "params":{"turnId":"turn","item":item}}))
            .ok_or("missing event")?;
            let SessionEvent::ToolChanged { item: live, .. } = event else {
                return Err("expected tool event".into());
            };
            assert_eq!(live.status, expected);
            if method == "item/completed" {
                let history = turn(
                    &json!({"id":"turn","status":"completed","items":[item]}),
                    "thread",
                );
                assert_eq!(
                    serde_json::to_value(&history.items[0].tool)?,
                    serde_json::to_value(live)?
                );
            }
        }
        let history = turn(
            &json!({"id":"turn","status":"interrupted","items":[item]}),
            "thread",
        );
        assert!(
            history.items[0]
                .tool
                .as_ref()
                .ok_or("missing tool")?
                .status
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn asynchronous_choices_survive_live_and_history_projection()
    -> Result<(), Box<dyn std::error::Error>> {
        let item = json!({"type":"agentMessage","id":"question","text":"Choose a scope",
            "delivery":"async","questions":[{"title":"Which scope?","options":["Research","Implementation"]}]});
        let history = turn(&json!({"id":"turn","items":[item]}), "thread");
        let event = crate::events::public_event(&json!({"method":"item/completed",
            "params":{"turnId":"turn","item":item}}))
        .ok_or("expected projected event")?;
        let SessionEvent::Message {
            delivery,
            questions,
            ..
        } = event
        else {
            return Err("expected a message".into());
        };
        assert_eq!(delivery.as_deref(), Some("async"));
        assert_eq!(questions.len(), 1);
        assert_eq!(questions[0].options, ["Research", "Implementation"]);
        assert_eq!(
            serde_json::to_value(questions)?,
            serde_json::to_value(&history.items[0].questions)?
        );
        assert!(super::questions(&json!({"questions":null})).is_empty());
        let free =
            super::questions(&json!({"questions":[{"title":"Your budget?","options":null}]}));
        assert_eq!(free.len(), 1);
        assert!(free[0].options.is_empty());
        Ok(())
    }
}

#[cfg(test)]
mod composer_message_tests {
    use super::*;
    #[test]
    fn only_the_resolved_context_part_is_omitted_from_user_message_display() {
        let context = format!("{}[]", super::super::action::REFERENCE_CONTEXT_LABEL);
        let input = serde_json::json!({"type":"userMessage","content":[
            {"type":"text","text":"Read @selected"},
            {"type":"text","text":context},
            {"type":"text","text":"Additional user text."}]});
        assert_eq!(item_text(&input), "Read @selected\nAdditional user text.");
        assert_eq!(
            item_text(&serde_json::json!({"type":"userMessage","content":[{"text":context}]})),
            context
        );
    }
}
