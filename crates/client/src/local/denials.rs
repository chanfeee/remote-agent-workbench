use remote_codex_core::desktop::GuardianDeniedAction;
use remote_codex_protocol::Fault;
use serde_json::{Map, Value, json};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const MAX_PENDING_DENIALS: usize = 8;
const DENIAL_TTL: Duration = Duration::from_secs(120);
const MAX_EVENT_BYTES: usize = 32 * 1024;

struct PendingDenial {
    value: PendingReview,
    received: Instant,
}

pub(super) struct PendingReview {
    pub(super) summary: GuardianDeniedAction,
    pub(super) event: Value,
}

#[derive(Default)]
pub(super) struct DeniedReviews {
    recent: VecDeque<PendingDenial>,
}

impl DeniedReviews {
    pub(super) fn observe(&mut self, denial: PendingReview) {
        let now = Instant::now();
        self.prune(now);
        if self
            .recent
            .iter()
            .any(|entry| entry.value.summary.review_id == denial.summary.review_id)
        {
            return;
        }
        self.recent.push_back(PendingDenial {
            value: denial,
            received: now,
        });
        while self.recent.len() > MAX_PENDING_DENIALS {
            self.recent.pop_front();
        }
    }

    pub(super) fn list(&mut self) -> Vec<GuardianDeniedAction> {
        self.prune(Instant::now());
        self.recent
            .iter()
            .map(|entry| entry.value.summary.clone())
            .collect()
    }

    pub(super) fn take(&mut self, review_id: &str) -> Result<PendingReview, Fault> {
        self.prune(Instant::now());
        let Some(index) = self
            .recent
            .iter()
            .position(|entry| entry.value.summary.review_id == review_id)
        else {
            return Err(stale_denial());
        };
        self.recent
            .remove(index)
            .map(|entry| entry.value)
            .ok_or_else(stale_denial)
    }

    pub(super) fn clear(&mut self) {
        self.recent.clear();
    }

    fn prune(&mut self, now: Instant) {
        self.recent
            .retain(|entry| now.duration_since(entry.received) < DENIAL_TTL);
    }
}

/// Convert only the official completed-review notification used by the desktop client.
/// This is an in-memory capability: callers must also verify the bound thread and reviewer.
pub(super) fn completed_denial(
    notification: &Value,
    thread_id: &str,
    received_at_ms: i64,
) -> Option<PendingReview> {
    if notification["method"] != "item/autoApprovalReview/completed"
        || text(notification, "/params/threadId")? != thread_id
    {
        return None;
    }
    let review = notification.pointer("/params/review")?;
    if review["status"] != "denied" {
        return None;
    }
    let id = clean_identifier(notification, "/params/reviewId")?;
    let target_item_id = clean_identifier(notification, "/params/targetItemId")?;
    let turn_id = clean_identifier(notification, "/params/turnId")?;
    let risk_level = text(notification, "/params/review/riskLevel")?;
    let user_authorization = text(notification, "/params/review/userAuthorization")?;
    let rationale = text(notification, "/params/review/rationale")?;
    if risk_level.is_empty() || user_authorization.is_empty() || rationale.trim().is_empty() {
        return None;
    }
    let decision_source = match notification.pointer("/params/decisionSource") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => Some(value.clone()),
        _ => return None,
    };
    let action = normalize_action(notification.pointer("/params/action")?)?;
    let action_kind = action.get("type")?.as_str()?.to_owned();
    let action_summary = serde_json::to_string_pretty(&action).ok()?;
    let event = json!({
        "id":id,
        "target_item_id":target_item_id,
        "turn_id":turn_id,
        "status":"denied",
        "risk_level":risk_level,
        "user_authorization":user_authorization,
        "rationale":rationale,
        "decision_source":decision_source,
        "action":action,
    });
    if serde_json::to_vec(&event).ok()?.len() > MAX_EVENT_BYTES {
        return None;
    }
    Some(PendingReview {
        summary: GuardianDeniedAction {
            review_id: id,
            target_item_id,
            turn_id,
            received_at_ms,
            risk_level,
            user_authorization,
            rationale,
            action_kind,
            action_summary,
        },
        event,
    })
}

pub(super) fn reviewer_enabled(runtime: &super::LocalRuntime) -> Result<bool, crate::ClientError> {
    let intent = runtime
        .intent
        .lock()
        .map_err(|_| crate::ClientError::RemoteResponse)?;
    Ok(matches!(
        intent.settings["approvalsReviewer"].as_str(),
        Some("auto_review" | "guardian_subagent")
    ))
}

pub(super) fn received_at_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            duration.as_millis().min(i64::MAX as u128) as i64
        })
}

impl super::LocalRuntime {
    pub(crate) fn denied_actions(&self) -> crate::Result<Vec<GuardianDeniedAction>> {
        if self.closed.borrow().is_some() || *self.lease.revoked.borrow() {
            return Err(crate::ClientError::Argument(
                "session control is no longer available",
            ));
        }
        let generation = self.current()?;
        if !reviewer_enabled(self)? {
            generation
                .denials
                .lock()
                .map_err(|_| crate::ClientError::RemoteResponse)?
                .clear();
            return Ok(Vec::new());
        }
        Ok(generation
            .denials
            .lock()
            .map_err(|_| crate::ClientError::RemoteResponse)?
            .list())
    }

    pub(crate) async fn approve_denied_action(&self, review_id: &str) -> crate::Result<()> {
        if review_id.trim().is_empty() || review_id.chars().any(char::is_control) {
            return Err(crate::ClientError::Argument("invalid automatic review ID"));
        }
        let _turn = self.turn_gate.lock().await;
        if self.closed.borrow().is_some() || *self.lease.revoked.borrow() {
            return Err(crate::ClientError::Argument(
                "session control is no longer available",
            ));
        }
        self.recovery.ready()?;
        let generation = self.current()?;
        if !reviewer_enabled(self)? {
            generation
                .denials
                .lock()
                .map_err(|_| crate::ClientError::RemoteResponse)?
                .clear();
            return Err(remote_codex_protocol::Fault::new(
                "GUARDIAN_REVIEW_DISABLED",
                "Automatic review is no longer enabled for this session.",
            )
            .into());
        }
        let pending = generation
            .denials
            .lock()
            .map_err(|_| crate::ClientError::RemoteResponse)?
            .take(review_id)?;
        if self.current()?.generation_id != generation.generation_id {
            return Err(remote_codex_protocol::Fault::new(
                "GUARDIAN_DENIAL_STALE",
                "The execution environment changed. Review the action again before approving it.",
            )
            .into());
        }
        generation
            .native
            .approve_guardian_denial(&pending.event)
            .await?;
        Ok(())
    }
}

fn normalize_action(action: &Value) -> Option<Value> {
    let kind = action.get("type")?.as_str()?;
    Some(match kind {
        "command" => json!({
            "type":"command",
            "source": command_source(action.get("source")?.as_str()?)?,
            "command": required_text(action, "command")?,
            "cwd": required_text(action, "cwd")?,
        }),
        "execve" => {
            let argv = action.get("argv")?.as_array()?;
            if argv.iter().any(|argument| !argument.is_string()) {
                return None;
            }
            json!({
                "type":"execve",
                "source": command_source(action.get("source")?.as_str()?)?,
                "program": required_text(action, "program")?,
                "argv": argv,
                "cwd": required_text(action, "cwd")?,
            })
        }
        "writeStdin" => {
            let process_id = action.get("processId")?;
            if !process_id.is_string() && !process_id.is_number() {
                return None;
            }
            json!({
                "type":"write_stdin",
                "approval_id": required_text(action, "approvalId")?,
                "process_id": process_id,
                "stdin": required_text(action, "stdin")?,
                "cwd": required_text(action, "cwd")?,
            })
        }
        "applyPatch" => {
            let files = action.get("files")?.as_array()?;
            if files.iter().any(|file| !file.is_object()) {
                return None;
            }
            json!({
                "type":"apply_patch",
                "cwd": required_text(action, "cwd")?,
                "files": files,
            })
        }
        "networkAccess" => {
            let protocol = match action.get("protocol")?.as_str()? {
                "http" => "http",
                "https" => "https",
                "socks5Tcp" => "socks5_tcp",
                "socks5Udp" => "socks5_udp",
                _ => return None,
            };
            let port = action.get("port")?;
            if !port.is_null() && !port.as_u64().is_some_and(|port| port <= u16::MAX as u64) {
                return None;
            }
            json!({
                "type":"network_access",
                "target": required_text(action, "target")?,
                "host": required_text(action, "host")?,
                "protocol": protocol,
                "port": port,
            })
        }
        "mcpToolCall" => {
            let mut result = Map::from_iter([
                ("type".into(), json!("mcp_tool_call")),
                ("server".into(), json!(required_text(action, "server")?)),
                (
                    "tool_name".into(),
                    json!(required_text(action, "toolName")?),
                ),
            ]);
            for (input, output) in [
                ("connectorId", "connector_id"),
                ("connectorName", "connector_name"),
                ("toolTitle", "tool_title"),
            ] {
                if let Some(value) = action.get(input) {
                    if !value.is_null() && !value.is_string() {
                        return None;
                    }
                    result.insert(output.into(), value.clone());
                }
            }
            Value::Object(result)
        }
        "requestPermissions" => {
            let permissions = action.get("permissions")?.as_object()?;
            let network = permissions.get("network")?;
            let file_system = permissions.get("fileSystem")?;
            json!({
                "type":"request_permissions",
                "reason": required_text(action, "reason")?,
                "permissions": {"network":network,"file_system":file_system},
            })
        }
        _ => return None,
    })
}

fn command_source(source: &str) -> Option<&'static str> {
    match source {
        "shell" => Some("shell"),
        "unifiedExec" => Some("unified_exec"),
        _ => None,
    }
}

fn required_text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str().filter(|value| !value.is_empty())
}

fn text(value: &Value, pointer: &str) -> Option<String> {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn clean_identifier(value: &Value, pointer: &str) -> Option<String> {
    let value = text(value, pointer)?;
    if value.trim().is_empty() || value.chars().any(char::is_control) {
        return None;
    }
    Some(value)
}

fn stale_denial() -> Fault {
    Fault::new(
        "GUARDIAN_DENIAL_STALE",
        "This automatic review denial is no longer available. Refresh the command and review it again.",
    )
}

#[cfg(test)]
mod tests;
