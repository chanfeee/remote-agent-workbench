use super::{LocalRuntime, approvals::Approvals};
use crate::{ClientError, Result};
use remote_codex_adapter::events;
use remote_codex_protocol::Fault;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct PendingRequests(HashMap<String, PendingRequest>);

struct PendingRequest {
    event: Value,
    native_id: Value,
    command_approval: bool,
}

impl PendingRequests {
    pub(super) fn record(
        &mut self,
        generation: u64,
        event: &mut Value,
        command_approval: bool,
    ) -> Result<()> {
        if self.0.len() >= 64 {
            return Err(ClientError::Argument("too many pending approvals"));
        }
        let native_id = event["id"].clone();
        event["id"] = scoped_id(generation, &native_id);
        self.0.insert(
            event["id"].to_string(),
            PendingRequest {
                event: event.clone(),
                native_id,
                command_approval,
            },
        );
        Ok(())
    }

    pub(super) fn resolve(&mut self, generation: u64, event: &mut Value) {
        let id = &mut event["params"]["requestId"];
        *id = scoped_id(generation, id);
        self.0.remove(&id.to_string());
    }

    pub(super) fn events(&self) -> impl Iterator<Item = &Value> {
        self.0.values().map(|request| &request.event)
    }

    pub(super) fn event(&self, id: &str) -> Option<&Value> {
        self.0.get(id).map(|request| &request.event)
    }

    pub(super) fn drain_ids(&mut self) -> impl Iterator<Item = String> + '_ {
        self.0.drain().map(|(id, _)| id)
    }

    fn respond(
        &mut self,
        generation: u64,
        mut response: Value,
        approvals: &Approvals,
        send: impl FnOnce(Value) -> std::result::Result<(), Fault>,
    ) -> std::result::Result<(), Fault> {
        let owner = response["id"]
            .as_str()
            .and_then(|id| id.strip_prefix("rc:"))
            .and_then(|id| id.split_once(':'))
            .and_then(|(owner, _)| owner.parse::<u64>().ok());
        if owner != Some(generation) {
            return Err(stale());
        }
        let id = response["id"].to_string();
        let request = self.0.get(&id).ok_or_else(stale)?;
        let valid = match (response.get("result"), response.get("error")) {
            (Some(_), None) => true,
            (None, Some(error)) => error["code"].is_i64() && error["message"].is_string(),
            _ => false,
        };
        if !valid {
            return Err(Fault::new(
                "INVALID_APPROVAL_RESPONSE",
                "invalid Codex response",
            ));
        }
        response["id"] = request.native_id.clone();
        if request.command_approval {
            let accepted = events::decision(&response)?;
            approvals
                .admit_response(&request.native_id.to_string(), accepted, || send(response))?;
        } else {
            send(response)?;
        }
        self.0.remove(&id);
        Ok(())
    }
}

fn scoped_id(generation: u64, native_id: &Value) -> Value {
    Value::String(format!("rc:{generation}:{native_id}"))
}

fn stale() -> Fault {
    Fault::new("STALE_APPROVAL", "approval is no longer pending")
}

impl LocalRuntime {
    pub(super) fn respond(&self, response: Value) -> Result<()> {
        let closed = self.closed.borrow();
        let revoked = self.lease.revoked.borrow();
        if closed.is_some() || *revoked {
            return Err(
                Fault::new("SESSION_CLOSED", "session control is no longer available").into(),
            );
        }
        // Keep admission and generation replacement mutually exclusive.
        let generation = self
            .generation
            .read()
            .map_err(|_| ClientError::RemoteResponse)?;
        generation
            .pending_requests
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?
            .respond(
                generation.generation_id,
                response,
                &generation.approvals,
                |value| generation.native.send(value),
            )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn response_admission_keeps_live_prompt_on_invalid_busy_or_stale_response() -> Result<()> {
        let mut pending = PendingRequests::default();
        let mut old = json!({"id":42});
        let mut prompt = old.clone();
        PendingRequests::default().record(7, &mut old, true)?;
        pending.record(8, &mut prompt, true)?;
        let approvals = Approvals::default();
        let id = &prompt["id"];
        for (response, code) in [
            (
                json!({"id":old["id"],"result":{"decision":"accept"}}),
                "STALE_APPROVAL",
            ),
            (
                json!({"id":id,"result":{"decision":"acceptForSession"}}),
                "UNSUPPORTED_APPROVAL_SCOPE",
            ),
            (json!({"id":id,"result":{}}), "UNSUPPORTED_APPROVAL_SCOPE"),
            (
                json!({"id":id,"result":{"decision":"accept"}}),
                "ENGINE_BUSY",
            ),
        ] {
            let mut enqueued = false;
            let result = pending.respond(8, response, &approvals, |_| {
                enqueued = true;
                Err(Fault::new("ENGINE_BUSY", "queue full"))
            });
            assert_eq!(result.err().map(|error| error.code).as_deref(), Some(code));
            assert_eq!(enqueued, code == "ENGINE_BUSY");
            assert_eq!(pending.event(&id.to_string()), Some(&prompt));
        }
        pending.respond(
            8,
            json!({"id":id,"result":{"decision":"accept"}}),
            &approvals,
            |value| {
                assert_eq!(value["id"], 42);
                Ok(())
            },
        )?;
        assert!(pending.event(&id.to_string()).is_none());
        let mut resolved = json!({"params":{"requestId":42}});
        pending.resolve(8, &mut resolved);
        assert_eq!(resolved["params"]["requestId"], *id);
        Ok(())
    }
}
