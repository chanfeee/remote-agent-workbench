use remote_codex_adapter::thread::OpenSource;
use remote_codex_protocol::{AGENT_WORKSPACE_READ_COMMAND, ExecutionCommand};
use serde_json::{Value, json};

pub(super) const SERVER_NAME: &str = "raw_agent_workspace";
pub(super) const CONFIG_KEY: &str = "mcp_servers.raw_agent_workspace";

pub(super) fn requested(source: OpenSource<'_>, restore: bool) -> bool {
    let fresh = match source {
        OpenSource::New => true,
        OpenSource::Frontend(creation) => !creation.is_fork(),
        OpenSource::Resume(_) => return restore,
    };
    fresh
        && matches!(
            std::env::var("REMOTE_CODEX_EXPERIMENTAL_WORKSPACE_READ").as_deref(),
            Ok("1")
        )
}

pub(super) fn native_supports(version: &str) -> bool {
    // These executors have been checked for remote MCP call-scoped sandbox metadata.
    matches!(version, "0.172.0" | "0.171.0-alpha.13.2")
}

pub(super) fn settings(
    offered: &ExecutionCommand,
    environment: &str,
    workspace: &str,
) -> Option<Value> {
    let [command, nonce] = offered.argv.as_slice() else {
        return None;
    };
    if command != AGENT_WORKSPACE_READ_COMMAND
        || uuid::Uuid::parse_str(nonce).is_err()
        || offered.cwd != workspace
        || environment.is_empty()
        || environment == "local"
    {
        return None;
    }
    Some(json!({
        "command": command,
        "args": [nonce],
        "cwd": workspace,
        "environment_id": environment,
        "enabled_tools": ["read_workspace_file"],
        "required": false
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command() -> ExecutionCommand {
        ExecutionCommand {
            argv: vec![
                AGENT_WORKSPACE_READ_COMMAND.into(),
                "7064d746-22cb-423d-8482-082fa8e874c8".into(),
            ],
            cwd: "/bound dir".into(),
        }
    }

    #[test]
    fn only_uses_the_service_command_in_the_bound_remote_environment()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut offered = command();
        let registration = settings(&offered, "raw-bound-environment", "/bound dir")
            .ok_or("expected bound workspace read configuration")?;
        assert_eq!(registration["environment_id"], "raw-bound-environment");
        assert_eq!(registration["cwd"], "/bound dir");
        assert_eq!(
            registration["enabled_tools"],
            json!(["read_workspace_file"])
        );
        assert!(settings(&offered, "local", "/bound dir").is_none());
        assert!(settings(&offered, "", "/bound dir").is_none());
        assert!(settings(&offered, "bound", "/other").is_none());
        offered.argv[0] = "/usr/bin/cat".into();
        assert!(settings(&offered, "bound", "/bound dir").is_none());
        offered = command();
        offered.argv[1] = "not-the-execution-nonce".into();
        assert!(settings(&offered, "bound", "/bound dir").is_none());
        offered = command();
        offered.argv.push("/other/file".into());
        assert!(settings(&offered, "bound", "/bound dir").is_none());
        Ok(())
    }

    #[test]
    fn persisted_resume_does_not_enable_the_experiment() {
        assert!(!requested(OpenSource::Resume("old"), false));
        assert!(requested(OpenSource::Resume("live"), true));
    }
}
