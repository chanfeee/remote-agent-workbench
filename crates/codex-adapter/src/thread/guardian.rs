use super::Thread;
use remote_codex_protocol::Fault;
use serde_json::{Value, json};

impl Thread {
    /// Ask native Codex to approve one previously denied Guardian action.
    /// The native response owns any retry; callers must never replay the action themselves.
    pub async fn approve_guardian_denial(&self, event: &Value) -> Result<Value, Fault> {
        if !valid_event(event) {
            return Err(Fault::new(
                "INVALID_GUARDIAN_DENIAL",
                "This automatic review denial is incomplete or unsupported.",
            ));
        }
        self.codex
            .engine
            .call(
                "thread/approveGuardianDeniedAction",
                json!({"threadId":self.binding.session.id,"event":event}),
            )
            .await
    }
}

fn valid_event(event: &Value) -> bool {
    [
        "id",
        "target_item_id",
        "turn_id",
        "risk_level",
        "user_authorization",
        "rationale",
    ]
    .iter()
    .all(|key| {
        event
            .get(*key)
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty())
    }) && event["status"] == "denied"
        && matches!(
            event.pointer("/action/type").and_then(Value::as_str),
            Some(
                "command"
                    | "execve"
                    | "write_stdin"
                    | "apply_patch"
                    | "network_access"
                    | "mcp_tool_call"
                    | "request_permissions"
            )
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_denied_assessment_events_with_supported_actions() {
        let event = json!({
            "id":"review-1",
            "target_item_id":"item-1",
            "turn_id":"turn-1",
            "status":"denied",
            "risk_level":"high",
            "user_authorization":"required",
            "rationale":"Fixture action was denied.",
            "decision_source":null,
            "action":{"type":"command","source":"shell","command":"printf fixture","cwd":"/tmp"}
        });
        assert!(valid_event(&event));
        let mut accepted = event.clone();
        accepted["status"] = json!("approved");
        assert!(!valid_event(&accepted));
        accepted = event;
        accepted["action"]["type"] = json!("unknown");
        assert!(!valid_event(&accepted));
    }
}
