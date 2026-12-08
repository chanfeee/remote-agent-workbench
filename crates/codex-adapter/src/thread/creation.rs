use super::{binding, execution_policy};
use remote_codex_core::{path, session::SessionBinding};
use remote_codex_protocol::Fault;
use serde_json::{Value, json};

#[cfg(test)]
mod tests;

/// A frontend creation request restricted to the workspace it already controls.
pub struct Creation {
    method: &'static str,
    params: Value,
    pub allow_full_access: bool,
}

impl Creation {
    pub fn prepare(
        method: &str,
        params: &Value,
        bound: &SessionBinding,
        full_access: bool,
    ) -> Result<Self, Fault> {
        Self::prepare_for_platform(method, params, bound, full_access, cfg!(windows))
    }

    fn prepare_for_platform(
        method: &str,
        params: &Value,
        bound: &SessionBinding,
        full_access: bool,
        windows: bool,
    ) -> Result<Self, Fault> {
        let method = match method {
            "thread/start" => "thread/start",
            "thread/fork" if params["threadId"] == bound.session.id => "thread/fork",
            _ => {
                return Err(Fault::new(
                    "SESSION_MISMATCH",
                    "select a session in this workspace",
                ));
            }
        };
        if params["path"].as_str().is_some_and(|path| !path.is_empty())
            || params["ephemeral"] == true
        {
            return Err(Fault::new(
                "UNSUPPORTED_CODEX_METHOD",
                "this workspace requires a bound, persistent thread",
            ));
        }
        let supplied = |key: &str| params.get(key).filter(|value| !value.is_null());
        let matches_cwd = |value: &Value| {
            value
                .as_str()
                .is_some_and(|cwd| path::matches_native_remote(cwd, &bound.session.cwd, windows))
        };
        if supplied("cwd").is_some_and(|value| !matches_cwd(value))
            || supplied("runtimeWorkspaceRoots").is_some_and(|value| {
                match value.as_array().map(Vec::as_slice) {
                    Some([]) => false,
                    Some([root]) => !matches_cwd(root),
                    _ => true,
                }
            })
            || supplied("environments").is_some_and(|value| {
                !matches!(value.as_array().map(Vec::as_slice), Some([environment])
                    if environment.as_object().is_some_and(|object| object.len() == 2)
                        && environment["environmentId"] == bound.environment_id
                        && matches_cwd(&environment["cwd"]))
            })
        {
            return Err(Fault::new(
                "WORKSPACE_SETTINGS_LOCKED",
                "new threads must preserve this execution workspace",
            ));
        }
        let mut policy = json!({});
        for key in ["permissions", "approvalsReviewer"] {
            if let Some(value) = params.get(key).filter(|v| !v.is_null()) {
                policy[key] = value.clone();
            }
        }
        if let Some(sandbox) = params["sandbox"].as_str() {
            policy["sandboxPolicy"] = json!({"type":match sandbox {
                "read-only" => "readOnly",
                "workspace-write" => "workspaceWrite",
                "danger-full-access" => "dangerFullAccess",
                _ => return Err(Fault::new("INVALID_NATIVE_SETTINGS", "unsupported sandbox mode")),
            }});
        }
        execution_policy::validate(&policy, bound, full_access)?;
        let mut safe = json!({"cwd":bound.session.cwd,"runtimeWorkspaceRoots":[bound.session.cwd]});
        for key in [
            "model",
            "modelProvider",
            "serviceTier",
            "approvalPolicy",
            "approvalsReviewer",
            "sandbox",
            "permissions",
            "threadSource",
            "historyMode",
        ] {
            if let Some(value) = params
                .get(key)
                .filter(|v| !v.is_null() || key == "serviceTier")
            {
                safe[key] = value.clone();
            }
        }
        if method == "thread/fork" {
            safe["threadId"] = json!(bound.session.id);
            safe["excludeTurns"] = json!(true);
            for key in ["beforeTurnId", "lastTurnId", "deferGoalContinuation"] {
                if let Some(value) = params.get(key).filter(|v| !v.is_null()) {
                    safe[key] = value.clone();
                }
            }
        }
        // Execution and extension configuration comes from the trusted recipe.
        // The TUI may carry local session flags that do not apply to this server.
        for key in [
            "model_reasoning_effort",
            "model_reasoning_summary",
            "model_verbosity",
            "personality",
            "web_search",
        ] {
            if let Some(value) = params["config"].get(key) {
                safe["config"][key] = value.clone();
            }
        }
        Ok(Self {
            method,
            params: safe,
            allow_full_access: full_access || binding::full_access(&bound.execution_mode),
        })
    }

    /// Only a desktop side chat can request an ephemeral fork, using the parent's bound settings.
    pub fn side(
        bound: &SessionBinding,
        full_access: bool,
        settings: &Value,
    ) -> Result<Self, Fault> {
        let sandbox = match settings
            .pointer("/sandboxPolicy/type")
            .and_then(Value::as_str)
        {
            Some("readOnly") => "read-only",
            Some("workspaceWrite") => "workspace-write",
            Some("dangerFullAccess") if full_access => "danger-full-access",
            _ => {
                return Err(Fault::new(
                    "SIDE_CHAT_SETTINGS",
                    "Cannot inherit the current chat's sandbox policy.",
                ));
            }
        };
        let mut request = json!({"threadId":bound.session.id,"sandbox":sandbox});
        for key in [
            "approvalPolicy",
            "approvalsReviewer",
            "model",
            "serviceTier",
        ] {
            if let Some(value) = settings.get(key) {
                request[key] = value.clone();
            }
        }
        let mut creation = Self::prepare("thread/fork", &request, bound, full_access)?;
        creation.allow_full_access = full_access;
        creation.params["ephemeral"] = json!(true);
        Ok(creation)
    }

    pub fn is_fork(&self) -> bool {
        self.method == "thread/fork"
    }

    pub(super) fn apply(&self, params: &mut Value) -> &'static str {
        if let Some(object) = params.as_object_mut() {
            if self.is_fork() {
                for key in ["environments", "dynamicTools"] {
                    object.remove(key);
                }
            }
            if self.params.get("permissions").is_some() {
                object.remove("sandbox");
            }
        }
        if let Some(overrides) = self.params.as_object() {
            for (key, value) in overrides {
                if key == "config" {
                    if let Some(config) = value.as_object() {
                        for (key, value) in config {
                            params["config"][key] = value.clone();
                        }
                    }
                } else {
                    params[key] = value.clone();
                }
            }
        }
        self.method
    }
}
