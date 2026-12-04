use super::{Thread, attachments, binding, execution_policy, settings};
use remote_codex_protocol::Fault;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OperationKind {
    Read,
    Turn,
    Steer,
    SessionCommand,
    Settings(Option<bool>),
    GoalStart,
    GoalDefine,
    GoalControl,
}

pub struct Operation {
    pub kind: OperationKind,
    method: String,
    params: Value,
}

impl Operation {
    pub fn client_message_id(&self) -> Option<&str> {
        matches!(self.kind, OperationKind::Turn | OperationKind::Steer)
            .then(|| self.params["clientUserMessageId"].as_str())
            .flatten()
    }
}

pub enum Prepared {
    Immediate(Value),
    Operation(Operation),
}

impl Thread {
    pub fn prepare(
        &self,
        method: &str,
        params: Value,
        persisted: bool,
        skills: &BTreeMap<String, String>,
    ) -> Result<Prepared, Fault> {
        self.prepare_with_scope(method, params, persisted, skills, false)
    }

    pub fn allows_descendant(method: &str) -> bool {
        matches!(
            method,
            "thread/read" | "thread/turns/list" | "thread/items/list" | "turn/interrupt"
        )
    }

    pub fn prepare_with_scope(
        &self,
        method: &str,
        mut params: Value,
        persisted: bool,
        skills: &BTreeMap<String, String>,
        is_descendant: bool,
    ) -> Result<Prepared, Fault> {
        if method == "initialize" {
            return Ok(Prepared::Immediate(self.codex.initialized.clone()));
        }
        if matches!(method, "thread/list" | "thread/loaded/list") {
            return Ok(Prepared::Immediate(if method == "thread/list" {
                json!({"data":[],"nextCursor":null})
            } else {
                json!({"data":[self.binding.session.id],"nextCursor":null})
            }));
        }
        let is_child = params["threadId"].as_str() != Some(&self.binding.session.id);
        validate_bound_thread(
            method,
            params["threadId"].as_str(),
            &self.binding.session.id,
            is_descendant && Self::allows_descendant(method),
        )?;
        if method == "thread/unsubscribe" {
            return Ok(Prepared::Immediate(json!({"status":"unsubscribed"})));
        }
        if !is_child && !persisted && matches!(method, "thread/turns/list" | "thread/items/list") {
            return Ok(Prepared::Immediate(
                json!({"data":[],"nextCursor":null,"backwardsCursor":null}),
            ));
        }
        let kind = match method {
            "thread/compact/start" => {
                settings::known_fields(&params, &["threadId"])?;
                OperationKind::SessionCommand
            }
            "review/start" => {
                settings::known_fields(&params, &["threadId", "target", "delivery"])?;
                validate_review_target(&params)?;
                OperationKind::SessionCommand
            }
            "fs/createDirectory" | "fs/writeFile" | "fs/readFile" => {
                attachments::prepare(method, &mut params, Path::new(&self.binding.codex_home))?;
                OperationKind::Read
            }
            "thread/goal/set" => {
                settings::known_fields(
                    &params,
                    &["threadId", "objective", "status", "tokenBudget", "origin"],
                )?;
                if params["status"] == "active"
                    || (params["objective"].is_string() && params["status"] != "paused")
                {
                    OperationKind::GoalStart
                } else if params["objective"].is_string() {
                    OperationKind::GoalDefine
                } else {
                    OperationKind::GoalControl
                }
            }
            "thread/goal/clear" => {
                settings::known_fields(&params, &["threadId", "origin"])?;
                OperationKind::GoalControl
            }
            "thread/metadata/update" => {
                settings::known_fields(
                    &params,
                    &["threadId", "daybreakEnabled", "gitInfo", "projectId"],
                )?;
                OperationKind::Read
            }
            "thread/settings/update" | "turn/settings/update" => {
                settings::prepare_thread(method, &mut params, &self.binding, cfg!(windows))?;
                OperationKind::Settings(permission_intent(&params))
            }
            "config/batchWrite" | "config/value/write" => {
                settings::prepare_config(method, &mut params, &self.binding, cfg!(windows))?;
                OperationKind::Read
            }
            "turn/start" => {
                binding::turn_params(&mut params, &self.binding, cfg!(windows));
                OperationKind::Turn
            }
            "turn/steer" => {
                if params["expectedTurnId"].as_str().is_none_or(str::is_empty) {
                    return Err(Fault::new(
                        "EXPECTED_TURN_REQUIRED",
                        "Select the running turn before sending a follow-up.",
                    ));
                }
                OperationKind::Steer
            }
            "thread/resume" => {
                // Native resume requires a rollout. An unsent draft has only its
                // thread/start response and no history or running turn to restore.
                if !persisted {
                    return Ok(Prepared::Immediate(self.bootstrap.clone()));
                }
                // The frontend may page history, but cannot replace the bound workspace
                // or override the live thread's settings while attaching.
                let page = params.get("initialTurnsPage").cloned();
                params = json!({"threadId":self.binding.session.id,"excludeTurns":true});
                if let Some(page) = page {
                    params["initialTurnsPage"] = page;
                }
                OperationKind::Read
            }
            "thread/read"
            | "thread/turns/list"
            | "thread/items/list"
            | "thread/goal/get"
            | "thread/name/set"
            | "turn/interrupt"
            | "model/list"
            | "collaborationMode/list"
            | "account/read"
            | "account/login/start"
            | "account/login/cancel"
            | "account/rateLimits/read"
            | "config/read"
            | "configRequirements/read"
            | "permissionProfile/list"
            | "skills/list"
            | "plugin/list"
            | "hooks/list"
            | "mcpServerStatus/list" => OperationKind::Read,
            _ => {
                return Err(Fault::new(
                    "UNSUPPORTED_CODEX_METHOD",
                    "this native operation is not validated for a bound remote workspace",
                ));
            }
        };
        if matches!(kind, OperationKind::Turn | OperationKind::Steer)
            && let Some(inputs) = params["input"].as_array_mut()
        {
            for input in inputs {
                if input["type"] == "skill"
                    && let Some(path) = input["path"].as_str().and_then(|p| skills.get(p))
                {
                    input["path"] = json!(path);
                }
            }
        }
        Ok(Prepared::Operation(Operation {
            kind,
            method: method.into(),
            params,
        }))
    }

    /// Check authority at dispatch, after the execution environment is ready.
    pub fn validate_execution(
        &self,
        operation: &Operation,
        full_access: bool,
    ) -> Result<(), Fault> {
        if operation.kind == OperationKind::Turn {
            execution_policy::validate(&operation.params, &self.binding, full_access)?;
        }
        Ok(())
    }

    pub async fn execute(&self, operation: Operation) -> Result<Value, Fault> {
        self.execute_traced(operation, None).await
    }

    #[doc(hidden)]
    pub async fn execute_traced(
        &self,
        operation: Operation,
        trace: Option<crate::engine::trace::Turn>,
    ) -> Result<Value, Fault> {
        self.codex
            .engine
            .call_traced(&operation.method, operation.params, trace)
            .await
    }
}

fn validate_review_target(params: &Value) -> Result<(), Fault> {
    if let Some(delivery) = params.get("delivery")
        && !delivery.is_null()
        && delivery != "inline"
    {
        return Err(Fault::new(
            "UNSUPPORTED_REVIEW_TARGET",
            "reviews must stay inline on the bound session",
        ));
    }
    let target = params.get("target").ok_or_else(invalid_review_target)?;
    match target["type"].as_str() {
        Some("uncommittedChanges") => settings::known_fields(target, &["type"]),
        Some("custom") => {
            settings::known_fields(target, &["type", "instructions"])?;
            if target["instructions"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty())
            {
                Ok(())
            } else {
                Err(invalid_review_target())
            }
        }
        // Native baseBranch and commit targets resolve Git state on the app-server
        // host. Remote base-branch reviews are converted to a custom target whose
        // instructions resolve the ref through the bound remote workspace.
        _ => Err(invalid_review_target()),
    }
}

fn invalid_review_target() -> Fault {
    Fault::new(
        "UNSUPPORTED_REVIEW_TARGET",
        "review only supports uncommitted changes or a remote-workspace custom target",
    )
}

fn validate_bound_thread(
    method: &str,
    target: Option<&str>,
    bound: &str,
    allowed_descendant: bool,
) -> Result<(), Fault> {
    let requires_binding =
        method.starts_with("thread/") || method.starts_with("turn/") || method == "review/start";
    if requires_binding && target != Some(bound) && !allowed_descendant {
        return Err(Fault::new(
            "SESSION_MISMATCH",
            "use remote-codex to select or create another session",
        ));
    }
    Ok(())
}

fn permission_intent(params: &Value) -> Option<bool> {
    if let Some(preset) = params["permissions"].as_str() {
        Some(preset == ":danger-full-access")
    } else {
        params
            .pointer("/sandboxPolicy/type")
            .and_then(Value::as_str)
            .map(|p| p == "dangerFullAccess")
    }
}

pub fn response(id: Value, result: Result<Value, Fault>) -> Value {
    match result {
        Ok(value) => json!({"id":id,"result":value}),
        Err(error) => {
            json!({"id":id,"error":{"code":-32000,"message":error.message,"data":{"code":error.code,"outcome_unknown":error.outcome_unknown}}})
        }
    }
}

#[cfg(test)]
mod action_scope_tests {
    use super::*;

    #[test]
    fn review_and_compact_are_restricted_to_the_bound_session() {
        for method in ["thread/compact/start", "review/start"] {
            assert!(validate_bound_thread(method, Some("bound"), "bound", false).is_ok());
            assert_eq!(
                validate_bound_thread(method, Some("other"), "bound", false)
                    .err()
                    .map(|fault| fault.code),
                Some("SESSION_MISMATCH".into())
            );
            assert!(validate_bound_thread(method, None, "bound", false).is_err());
        }
    }

    #[test]
    fn review_rejects_targets_that_resolve_git_on_the_app_server_host() {
        for target in [
            json!({"type":"baseBranch","branch":"main"}),
            json!({"type":"commit","sha":"abc123"}),
            json!({"type":"uncommittedChanges","path":"/client/path"}),
            json!({"type":"custom","instructions":" "}),
        ] {
            assert!(validate_review_target(&json!({"target":target})).is_err());
        }
        assert!(validate_review_target(&json!({"target":{"type":"uncommittedChanges"}})).is_ok());
        assert!(
            validate_review_target(
                &json!({"target":{"type":"custom","instructions":"resolve on remote"}})
            )
            .is_ok()
        );
        assert!(
            validate_review_target(
                &json!({"target":{"type":"uncommittedChanges"},"delivery":"separate"})
            )
            .is_err()
        );
    }
}
