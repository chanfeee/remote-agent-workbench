use super::{Generation, LocalRuntime};
use crate::{ClientError, Result};
use remote_codex_core::{
    composer::{ComposerReference, ReferenceKind},
    session::{HistoryPage, SessionBinding},
};
use serde_json::{Value, json};

impl LocalRuntime {
    pub(super) async fn reference_context(
        &self,
        generation: &Generation,
        references: &mut Vec<ComposerReference>,
    ) -> Result<Vec<Value>> {
        let mut context = Vec::new();
        let mut native = Vec::new();
        for reference in references.drain(..) {
            match reference.kind {
                ReferenceKind::Thread => {
                    let id = reference
                        .path
                        .strip_prefix("thread://")
                        .ok_or(ClientError::RemoteResponse)?;
                    let binding = self.store.session_binding(id).await?;
                    if !same_workspace(&self.binding, &binding) || binding.session.id != id {
                        return Err(ClientError::Argument(
                            "The selected chat belongs to another workspace or account.",
                        ));
                    }
                    let page = super::history::read(&self.recipe.program, &binding, None).await?;
                    context.push(json!({"source":reference.path,"title":reference.name,"recentMessages":excerpt(&page)}));
                }
                ReferenceKind::Skill
                    if generation
                        .skills
                        .remote_entries()
                        .any(|item| item.path == reference.path) =>
                {
                    // A remote-only path must never be opened by a same-named local skill.
                    context.push(json!({"selectedRemoteSkill":reference.name,"remoteSkillFile":reference.path}));
                    continue;
                }
                ReferenceKind::Resource => {
                    context.push(generation.native.resource_context(&reference).await?);
                }
                ReferenceKind::Host => {
                    let value = crate::application::composer_host::resolve(
                        &self.binding.session.id,
                        &reference,
                    )
                    .await?;
                    context.push(json!({"hostReference":reference.path,"name":reference.name,"content":value}));
                    // These object namespaces belong to the desktop host, not to a local file handler.
                    continue;
                }
                ReferenceKind::Tab => {
                    context.push(json!({"selectedBrowserTab":reference.path,"title":reference.name,"resolve":"Use the selected browser plugin to verify the exact tab snapshot before using it. If it changed or closed, report it as unavailable."}));
                }
                ReferenceKind::Subagent => {
                    context.push(json!({"name":reference.name,"reference":reference.path}));
                }
                _ => {}
            }
            native.push(reference);
        }
        if serde_json::to_vec(&context)?.len() > 128 * 1024 {
            return Err(ClientError::Argument(
                "The selected context exceeds 128 KiB. Select fewer references.",
            ));
        }
        *references = native;
        Ok(context)
    }
}

fn same_workspace(current: &SessionBinding, other: &SessionBinding) -> bool {
    current.server_id == other.server_id
        && current.remote_identity == other.remote_identity
        && current.codex_home == other.codex_home
        && current.session.cwd == other.session.cwd
        && !other.session.archived
}

fn excerpt(page: &HistoryPage) -> Value {
    // RAW pages turns newest first, but returns the items of each turn in chronological order.
    let mut messages = Vec::new();
    let mut remaining = 2000;
    let mut truncated = page.next_cursor.is_some();
    for item in page.turns.iter().flat_map(|turn| turn.items.iter().rev()) {
        if !matches!(item.kind.as_str(), "agentMessage" | "userMessage") || item.text.is_empty() {
            continue;
        }
        if remaining == 0 {
            truncated = true;
            break;
        }
        let text: String = item.text.chars().take(remaining).collect();
        truncated |= text.len() != item.text.len();
        remaining -= text.chars().count();
        messages.push(
            json!({"role":if item.kind=="userMessage" {"user"} else {"assistant"}, "text":text}),
        );
    }
    messages.reverse();
    json!({"messages":messages,"truncated":truncated})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thread_excerpts_preserve_dialogue_order_and_skip_tool_output() -> Result<()> {
        let page: HistoryPage = serde_json::from_value(json!({
            "session":{"id":"s","title":"s","cwd":"/p","created_at":0,"updated_at":0,"archived":false,"state":"idle"},
            "turns":[
                {"id":"new","status":"completed","items":[{"id":"u","kind":"userMessage","text":"second question"},{"id":"t","kind":"commandExecution","text":"tool-only data"},{"id":"a","kind":"agentMessage","text":"second reply"}]},
                {"id":"old","status":"completed","items":[{"id":"old","kind":"userMessage","text":"first question"}]}
            ],
            "next_cursor":"older"
        }))?;
        let excerpt = excerpt(&page);
        assert_eq!(excerpt["truncated"], true);
        assert_eq!(
            excerpt["messages"],
            json!([
                {"role":"user","text":"first question"},{"role":"user","text":"second question"},{"role":"assistant","text":"second reply"}
            ])
        );
        Ok(())
    }
}
