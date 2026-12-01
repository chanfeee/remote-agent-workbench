use super::LocalRuntime;
use remote_codex_core::{desktop::ToolItem, session::SessionEvent};
use std::collections::VecDeque;

// Normally the service delivers its observation before the native command
// completes. A background command can finish after its chat item is visible.
// Keep recent display items so a late patch can update the live view too.
#[derive(Default)]
pub(super) struct RecentCommands {
    revision: u64,
    items: VecDeque<(String, ToolItem)>,
}

impl RecentCommands {
    fn sync_revision(&mut self, runtime: &LocalRuntime) {
        let revision = runtime.history_revision();
        if revision != self.revision {
            self.items.clear();
            self.revision = revision;
        }
    }

    pub(super) async fn observe(
        &mut self,
        runtime: &LocalRuntime,
        turn: &str,
        tool: &mut ToolItem,
    ) {
        if tool.kind != "commandExecution" || turn.is_empty() || tool.id.is_empty() {
            return;
        }
        self.sync_revision(runtime);
        self.items
            .retain(|(t, item)| t != turn || item.id != tool.id);
        if tool.changes.is_empty() && !merge(runtime, turn, tool).await {
            if self.items.len() == 64 {
                self.items.pop_front();
            }
            self.items.push_back((turn.to_owned(), tool.clone()));
        }
    }

    pub(super) async fn refresh(&mut self, runtime: &LocalRuntime, id: Option<&str>) {
        self.sync_revision(runtime);
        let items = std::mem::take(&mut self.items);
        for (turn_id, mut item) in items {
            if id.is_none_or(|id| id == item.id) && merge(runtime, &turn_id, &mut item).await {
                if self.revision != runtime.history_revision() {
                    self.sync_revision(runtime);
                    return;
                }
                let _ = runtime
                    .events
                    .send(SessionEvent::ToolChanged { turn_id, item });
            } else {
                self.items.push_back((turn_id, item));
            }
        }
    }
}

async fn merge(runtime: &LocalRuntime, turn: &str, tool: &mut ToolItem) -> bool {
    let binding = &runtime.binding;
    match runtime
        .store
        .shell_changes(&binding.server_id, &binding.session.id, turn, &tool.id)
        .await
    {
        Ok(changes) => {
            tool.changes = changes;
            !tool.changes.is_empty()
        }
        Err(error) => {
            let _ = runtime.events.send(SessionEvent::Warning {
                message: format!("Could not read this command's file changes: {error}"),
            });
            false
        }
    }
}
