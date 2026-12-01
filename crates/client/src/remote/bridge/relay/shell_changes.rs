use super::*;
use remote_codex_core::desktop::FileChange;
use serde_json::Value;
use std::collections::HashMap;

pub(super) struct ShellChanges {
    pub(super) thread_id: String,
    pub(super) item_id: String,
    pub(super) process_id: String,
    pub(super) changes: Vec<FileChange>,
}

const MAX_SHELL_CORRELATIONS: usize = 256;

#[derive(Clone, Debug, Eq, PartialEq)]
struct CommandIdentity {
    thread_id: String,
    item_id: String,
}

struct PendingShellCommand {
    process_id: String,
    identity: CommandIdentity,
}

#[derive(Default)]
pub(super) struct ShellCorrelations {
    pending: HashMap<String, PendingShellCommand>,
    active: HashMap<String, CommandIdentity>,
}

impl ShellCorrelations {
    pub(super) fn track_start(&mut self, message: &Value) {
        if message["method"] != "process/start"
            || self.pending.len() + self.active.len() >= MAX_SHELL_CORRELATIONS
        {
            return;
        }
        let Some(request_id) = request_key(message.get("id")) else {
            return;
        };
        let Some((process_id, identity)) = command_identity(message) else {
            return;
        };
        self.pending
            .entry(request_id)
            .or_insert(PendingShellCommand {
                process_id,
                identity,
            });
    }

    pub(super) fn observe_response(&mut self, message: &Value) {
        if message.get("method").is_some() {
            return;
        }
        let Some(request_id) = request_key(message.get("id")) else {
            return;
        };
        let Some(pending) = self.pending.remove(&request_id) else {
            return;
        };
        if message.get("error").is_none()
            && self.active.len() < MAX_SHELL_CORRELATIONS
            && !self.active.contains_key(&pending.process_id)
        {
            self.active.insert(pending.process_id, pending.identity);
        }
    }

    pub(super) fn matches(&self, update: &ShellChanges) -> bool {
        let identity_matches = |identity: &CommandIdentity| {
            identity.thread_id == update.thread_id && identity.item_id == update.item_id
        };
        self.active
            .get(&update.process_id)
            .is_some_and(identity_matches)
            || self.pending.values().any(|pending| {
                pending.process_id == update.process_id && identity_matches(&pending.identity)
            })
    }

    pub(super) fn process_exited(&mut self, message: &Value) {
        if message["method"] != "process/exited" {
            return;
        }
        let Some(process_id) = message.pointer("/params/processId").and_then(Value::as_str) else {
            return;
        };
        self.active.remove(process_id);
        self.pending
            .retain(|_, pending| pending.process_id != process_id);
    }
}

fn request_key(id: Option<&Value>) -> Option<String> {
    id.filter(|value| value.is_string() || value.is_number())
        .map(Value::to_string)
}

fn command_identity(message: &Value) -> Option<(String, CommandIdentity)> {
    let params = &message["params"];
    let valid = |value: &Value| {
        value
            .as_str()
            .filter(|value| {
                !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
            })
            .map(str::to_owned)
    };
    Some((
        valid(&params["processId"])?,
        CommandIdentity {
            thread_id: valid(&params["metadata"]["threadId"])?,
            item_id: valid(&params["metadata"]["toolCallId"])?,
        },
    ))
}

pub(super) fn shell_changes(message: &Value) -> Result<ShellChanges> {
    let params = &message["params"];
    let thread_id = params["threadId"]
        .as_str()
        .filter(|value| {
            !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
        })
        .ok_or(ClientError::RemoteResponse)?;
    let item_id = params["itemId"]
        .as_str()
        .filter(|value| {
            !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
        })
        .ok_or(ClientError::RemoteResponse)?;
    let process_id = params["processId"]
        .as_str()
        .filter(|value| {
            !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
        })
        .ok_or(ClientError::RemoteResponse)?;
    let changes: Vec<FileChange> = serde_json::from_value(params["changes"].clone())?;
    if changes
        .iter()
        .any(|change| change.path.is_empty() || change.diff.is_empty())
    {
        return Err(ClientError::RemoteResponse);
    }
    Ok(ShellChanges {
        thread_id: thread_id.into(),
        item_id: item_id.into(),
        process_id: process_id.into(),
        changes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_change_event_keeps_exact_native_thread_and_item_identity() -> Result<()> {
        let event = shell_changes(&serde_json::json!({
            "method":"remoteCodex/shellChanges",
            "params":{
                "threadId":"native-thread",
                "itemId":"call_native_tool",
                "processId":"54693-native-process",
                "changes":[{"path":"created.txt","diff":"+line\n"}]
            }
        }))?;
        assert_eq!(event.thread_id, "native-thread");
        assert_eq!(event.item_id, "call_native_tool");
        assert_eq!(event.changes.len(), 1);
        assert_eq!(event.changes[0].path, "created.txt");
        assert_eq!(event.changes[0].diff, "+line\n");
        Ok(())
    }

    #[test]
    fn shell_change_event_requires_a_command_item_identity() {
        assert!(
            shell_changes(&serde_json::json!({
                "method":"remoteCodex/shellChanges",
                "params":{
                    "threadId":"native-thread",
                    "processId":"54693-native-process",
                    "changes":[{"path":"created.txt","diff":"+line\n"}]
                }
            }))
            .is_err()
        );
    }

    #[test]
    fn shell_changes_match_pending_or_active_process_identity_exactly() -> Result<()> {
        let start = serde_json::json!({
            "id": 7,
            "method": "process/start",
            "params": {
                "processId": "54693-native-process",
                "metadata": {"threadId":"native-thread", "toolCallId":"call_native_tool"}
            }
        });
        let mut correlations = ShellCorrelations::default();
        correlations.track_start(&start);
        let update = shell_changes(&serde_json::json!({
            "method":"remoteCodex/shellChanges",
            "params":{
                "threadId":"native-thread",
                "itemId":"call_native_tool",
                "processId":"54693-native-process",
                "changes":[{"path":"created.txt","diff":"+line\n"}]
            }
        }))?;
        // process/output and process/exited may precede the native start
        // response; the exact pending request still establishes ownership.
        assert!(correlations.matches(&update));

        correlations.observe_response(&serde_json::json!({"id":7,"result":{}}));
        assert!(correlations.matches(&update));

        let wrong_process = shell_changes(&serde_json::json!({
            "params":{"threadId":"native-thread","itemId":"call_native_tool",
                "processId":"other-process","changes":[]}
        }))?;
        let wrong_thread = shell_changes(&serde_json::json!({
            "params":{"threadId":"other-thread","itemId":"call_native_tool",
                "processId":"54693-native-process","changes":[]}
        }))?;
        let wrong_item = shell_changes(&serde_json::json!({
            "params":{"threadId":"native-thread","itemId":"other-call",
                "processId":"54693-native-process","changes":[]}
        }))?;
        assert!(!correlations.matches(&wrong_process));
        assert!(!correlations.matches(&wrong_thread));
        assert!(!correlations.matches(&wrong_item));

        correlations.process_exited(&serde_json::json!({
            "method":"process/exited",
            "params":{"processId":"54693-native-process"}
        }));
        assert!(!correlations.matches(&update));
        Ok(())
    }

    #[test]
    fn process_exit_before_start_response_clears_pending_correlation() -> Result<()> {
        let mut correlations = ShellCorrelations::default();
        correlations.track_start(&serde_json::json!({
            "id":"request-late",
            "method":"process/start",
            "params":{"processId":"process-late",
                "metadata":{"threadId":"thread-late","toolCallId":"call-late"}}
        }));
        let update = shell_changes(&serde_json::json!({
            "params":{"threadId":"thread-late","itemId":"call-late",
                "processId":"process-late","changes":[]}
        }))?;
        assert!(correlations.matches(&update));

        correlations.process_exited(&serde_json::json!({
            "method":"process/exited",
            "params":{"processId":"process-late"}
        }));
        assert!(!correlations.matches(&update));

        correlations.observe_response(&serde_json::json!({
            "id":"request-late",
            "result":{}
        }));
        assert!(!correlations.matches(&update));
        assert!(correlations.active.is_empty());
        assert!(correlations.pending.is_empty());
        Ok(())
    }

    #[test]
    fn failed_and_unmatched_starts_cannot_authorize_shell_changes() -> Result<()> {
        let mut correlations = ShellCorrelations::default();
        correlations.track_start(&serde_json::json!({
            "id":"request-1",
            "method":"process/start",
            "params":{"processId":"process-1",
                "metadata":{"threadId":"thread-1","toolCallId":"call-1"}}
        }));
        correlations.observe_response(&serde_json::json!({
            "id":"request-1",
            "error":{"code":-32000,"message":"start failed"}
        }));
        let failed = shell_changes(&serde_json::json!({
            "params":{"threadId":"thread-1","itemId":"call-1",
                "processId":"process-1","changes":[]}
        }))?;
        assert!(!correlations.matches(&failed));

        correlations.observe_response(&serde_json::json!({
            "id":"request-unknown",
            "result":{}
        }));
        assert!(!correlations.matches(&failed));
        Ok(())
    }

    #[test]
    fn shell_process_correlation_has_a_fixed_bound() {
        let mut correlations = ShellCorrelations::default();
        for index in 0..(MAX_SHELL_CORRELATIONS + 10) {
            correlations.track_start(&serde_json::json!({
                "id":index,
                "method":"process/start",
                "params":{"processId":format!("process-{index}"),
                    "metadata":{"threadId":"thread","toolCallId":format!("call-{index}")}}
            }));
        }
        assert_eq!(correlations.pending.len(), MAX_SHELL_CORRELATIONS);
    }
}
