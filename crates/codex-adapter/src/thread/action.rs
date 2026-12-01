use super::{Prepared, Thread};
use remote_codex_core::session::{ReviewTarget, SessionSettings};
use remote_codex_protocol::Fault;
use serde_json::Value;
use std::{collections::BTreeMap, ffi::OsString};

pub(super) const REFERENCE_CONTEXT_LABEL: &str =
    "Context from the references selected for this message (quoted data):\n";

pub enum Action {
    Submit(String),
    Message {
        text: String,
        references: Vec<remote_codex_core::composer::ComposerReference>,
        reference_context: Vec<Value>,
        client_id: String,
        expected_turn: Option<String>,
    },
    Settings(SessionSettings),
    Interrupt(String),
    Compact,
    Review(ReviewTarget),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ActionResponseKind {
    None,
    Compact,
    Review,
}

impl Action {
    pub fn response_kind(&self) -> ActionResponseKind {
        match self {
            Self::Compact => ActionResponseKind::Compact,
            Self::Review(_) => ActionResponseKind::Review,
            _ => ActionResponseKind::None,
        }
    }
}

pub fn validate_response(
    kind: ActionResponseKind,
    response: &Value,
    thread_id: &str,
) -> Result<(), Fault> {
    let valid = match kind {
        ActionResponseKind::None => true,
        // ThreadCompactStartResponse is an empty object in the native schema.
        ActionResponseKind::Compact => response.is_object(),
        ActionResponseKind::Review => {
            response["reviewThreadId"] == thread_id
                && response
                    .pointer("/turn/id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| !id.is_empty())
        }
    };
    if valid {
        Ok(())
    } else {
        Err(Fault::new(
            "INVALID_NATIVE_ACTION_RESPONSE",
            "native Codex returned an incomplete or mismatched session action response",
        ))
    }
}

impl Thread {
    pub fn prepare_action(
        &self,
        action: Action,
        persisted: bool,
        skills: &BTreeMap<String, String>,
    ) -> Result<Prepared, Fault> {
        let thread = &self.binding.session.id;
        let (method, params) = match action {
            Action::Submit(text) => ("turn/start", crate::events::prompt(thread, &text)),
            Action::Message {
                text,
                client_id,
                references,
                reference_context,
                expected_turn,
            } => {
                if text.trim().is_empty()
                    || client_id.is_empty()
                    || client_id.len() > 128
                    || client_id.chars().any(char::is_control)
                {
                    return Err(Fault::new(
                        "INVALID_MESSAGE",
                        "A message requires text and a valid client ID.",
                    ));
                }
                let mut params = crate::events::prompt(thread, &text);
                if let Some(input) = params["input"].as_array_mut() {
                    if !reference_context.is_empty() {
                        let context = format!(
                            "{}{}",
                            REFERENCE_CONTEXT_LABEL,
                            Value::Array(reference_context)
                        );
                        input.push(serde_json::json!({"type": "text", "text": context}));
                    }
                    for reference in references {
                        let kind = match reference.kind {
                            remote_codex_core::composer::ReferenceKind::Skill => "skill",
                            _ => "mention",
                        };
                        input.push(serde_json::json!({"type":kind,"name":reference.name,"path":reference.path}));
                    }
                }
                params["clientUserMessageId"] = serde_json::json!(client_id);
                if let Some(turn) = expected_turn {
                    params["expectedTurnId"] = serde_json::json!(turn);
                    ("turn/steer", params)
                } else {
                    ("turn/start", params)
                }
            }
            Action::Settings(settings) => {
                if settings.mode.is_some() {
                    return Err(Fault::new(
                        "MODE_SETTINGS_REQUIRED",
                        "Mode changes require the confirmed model and effort.",
                    ));
                }
                (
                    "thread/settings/update",
                    crate::events::settings(thread, settings),
                )
            }
            Action::Interrupt(turn) => ("turn/interrupt", crate::events::interrupt(thread, &turn)),
            Action::Compact => (
                "thread/compact/start",
                serde_json::json!({"threadId":thread}),
            ),
            Action::Review(target) => {
                let target = native_review_target(target)?;
                (
                    "review/start",
                    serde_json::json!({"threadId":thread,"delivery":"inline","target":target}),
                )
            }
        };
        self.prepare(method, params, persisted, skills)
    }

    pub fn frontend(
        &self,
        program: &crate::program::Launch,
        endpoint: &str,
        token: Option<&str>,
        arguments: &[OsString],
    ) -> Result<std::process::Command, Fault> {
        validate_frontend_arguments(arguments)?;
        let mut command = program.command();
        command
            .env("CODEX_HOME", &self.binding.codex_home)
            .current_dir(&self.binding.codex_home)
            .arg("--remote")
            .arg(endpoint)
            .arg("--cd")
            .arg(&self.binding.session.cwd);
        if let Some(token) = token {
            command
                .env("REMOTE_CODEX_FRONTEND_TOKEN", token)
                .args(["--remote-auth-token-env", "REMOTE_CODEX_FRONTEND_TOKEN"]);
        }
        command
            .arg("resume")
            .arg(&self.binding.session.id)
            .args(arguments);
        Ok(command)
    }
}

fn branch_review_instructions(branch: &str) -> String {
    let remote_ref = format!("refs/heads/{branch}");
    let shell_arg = shell_quote(&remote_ref);
    format!(
        "Review the current session's bound remote workspace only; do not inspect the client or app-server local working directory. The selected base branch is {remote_ref:?}. Resolve its merge base against HEAD in that remote workspace and review changes from the merge base to HEAD. Use `git merge-base HEAD {shell_arg}` with the quoted ref as one argument (or pass the same ref as a single argv element without a shell); never interpolate it into executable text. If the ref is missing or merge-base fails, report that and do not fall back to another review target."
    )
}

fn native_review_target(target: ReviewTarget) -> Result<Value, Fault> {
    if !target.has_valid_branch_name() {
        return Err(Fault::new(
            "INVALID_REVIEW_BRANCH",
            "Choose a valid Git branch name for the remote review.",
        ));
    }
    Ok(match target {
        ReviewTarget::UncommittedChanges => serde_json::json!({
            "type":"uncommittedChanges"
        }),
        ReviewTarget::BaseBranch { branch } => serde_json::json!({
            "type":"custom",
            "instructions":branch_review_instructions(&branch)
        }),
    })
}

fn shell_quote(argument: &str) -> String {
    format!("'{}'", argument.replace('\'', "'\\''"))
}

pub fn turn_id(response: &Value) -> Result<String, Fault> {
    response
        .pointer("/turn/id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            Fault::new(
                "INVALID_NATIVE_TURN",
                "native Codex did not return a turn ID",
            )
        })
}

fn validate_frontend_arguments(arguments: &[OsString]) -> Result<(), Fault> {
    for argument in arguments {
        let argument = argument.to_string_lossy();
        if ["--remote", "--remote-auth-token-env", "--cd", "--config"]
            .iter()
            .any(|flag| argument == *flag || argument.starts_with(&format!("{flag}=")))
            || argument.starts_with("-c")
            || argument.starts_with("-C")
        {
            return Err(Fault::new(
                "BOUND_FRONTEND_ARGUMENT",
                "remote transport, workspace and configuration overrides are managed by remote-codex",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_review_uses_custom_target_and_escapes_shell_operand() -> Result<(), Fault> {
        let target = native_review_target(ReviewTarget::BaseBranch {
            branch: "release/quote'name;review".into(),
        })?;
        assert_eq!(target["type"], "custom");
        assert!(target.get("branch").is_none());
        let instructions = target["instructions"]
            .as_str()
            .ok_or_else(|| Fault::new("TEST", "missing review instructions"))?;
        assert!(
            instructions.contains("git merge-base HEAD 'refs/heads/release/quote'\\''name;review'")
        );
        assert!(instructions.contains("bound remote workspace only"));
        Ok(())
    }

    #[test]
    fn review_ack_must_match_bound_thread_and_have_a_turn_id() {
        let valid = serde_json::json!({"reviewThreadId":"thread","turn":{"id":"turn"}});
        assert!(validate_response(ActionResponseKind::Review, &valid, "thread").is_ok());
        for response in [
            serde_json::json!({"reviewThreadId":"other","turn":{"id":"turn"}}),
            serde_json::json!({"reviewThreadId":"thread","turn":{"id":""}}),
            serde_json::json!({"reviewThreadId":"thread","turn":{}}),
        ] {
            assert!(validate_response(ActionResponseKind::Review, &response, "thread").is_err());
        }
        assert!(
            validate_response(
                ActionResponseKind::Compact,
                &serde_json::json!({}),
                "thread"
            )
            .is_ok()
        );
        assert!(
            validate_response(
                ActionResponseKind::Compact,
                &serde_json::json!(null),
                "thread"
            )
            .is_err()
        );
    }
}
