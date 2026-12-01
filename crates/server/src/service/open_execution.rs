use super::Service;
use crate::{Result, config::canonical_directory, execution::Execution};
use remote_codex_protocol::{Call, ExecutionCommand, ExecutionRuntime, Fault, Request};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

impl Service {
    pub(super) async fn open_execution(
        &self,
        call: &Call,
        channel: &str,
        selected: &ExecutionRuntime,
        revision: i64,
        mcp: &[ExecutionCommand],
    ) -> Result<Value> {
        let workspace_read = matches!(&call.request, Request::OpenAgentWorkspaceExecution { .. });
        if workspace_read && call.expected_identity.as_ref() != Some(&self.store.identity) {
            return Err(Fault::new(
                "CONNECTION_DENIED",
                "Workspace reading requires a verified installation identity",
            ));
        }
        let (require_sandbox, workspace) = match &call.request {
            Request::OpenAgentWorkspaceExecution {
                workspace,
                require_sandbox,
                ..
            } => (
                *require_sandbox,
                Some(PathBuf::from(canonical_directory(workspace).await?)),
            ),
            Request::OpenWorkspaceExecution {
                workspace,
                require_sandbox,
                ..
            } => (
                *require_sandbox,
                canonical_directory(workspace).await.ok().map(PathBuf::from),
            ),
            Request::OpenSandboxedExecution { .. } => (true, None),
            _ => (false, None),
        };
        uuid::Uuid::parse_str(channel)
            .map_err(|_| Fault::new("INVALID_EXECUTION", "invalid execution identity"))?;
        let mut executions = self.executions.lock().await;
        self.check_accepting_work()?;
        executions.retain(|_, v| v.alive.load(Ordering::Acquire));
        if let Some(owner) = self.store.channel_owner(channel).await? {
            if owner != call.profile {
                return Err(Fault::new(
                    "EXECUTION_DENIED",
                    "execution belongs to another owner",
                ));
            }
            if let Some(execution) = executions.get(channel) {
                if execution.runtime != *selected
                    || execution.workspace != workspace
                    || (execution.workspace_read.is_some() && !workspace_read)
                    || (require_sandbox && execution.unrestricted)
                {
                    return Err(Fault::new(
                        "EXECUTION_CONFLICT",
                        "execution channel already uses different runtime settings",
                    ));
                }
                return Ok(opened_execution(channel, execution, workspace_read));
            }
            return Err(Fault::unknown(
                "previous execution backend stopped; create a new execution channel",
            ));
        }
        if executions.len() >= 64 {
            return Err(Fault::new(
                "CAPACITY_EXCEEDED",
                "too many active execution channels",
            ));
        }
        let (mut runtime, updates) = self.profiles.snapshot(&call.profile).await?;
        if runtime.config.revision != revision {
            return Err(Fault::new(
                "REVISION_CONFLICT",
                "environment configuration changed before execution",
            ));
        }
        if mcp.len() > 64
            || mcp.iter().any(|cmd| {
                cmd.argv.is_empty()
                    || cmd.argv.first().is_some_and(|item| {
                        item == remote_codex_protocol::AGENT_WORKSPACE_READ_COMMAND
                    })
                    || !Path::new(&cmd.cwd).is_absolute()
            })
        {
            return Err(Fault::new("INVALID_MCP", "invalid authorized MCP command"));
        }
        runtime.unrestricted &= !require_sandbox;
        runtime.mcp = mcp.to_vec();
        if workspace_read {
            let root = workspace
                .as_deref()
                .ok_or_else(crate::workspace_read::unavailable)?;
            // The experiment is optional on valid user workspaces that
            // cannot establish a safe root binding on this Linux host.
            runtime.workspace_read = crate::workspace_read::LaunchBinding::new(root).ok();
        }
        runtime.shell_workspace = workspace.map(|root| crate::execution::ShellWorkspace {
            root,
            windows: self.command_windows.clone(),
        });
        let execution = Execution::start(
            &self.root,
            channel,
            &call.profile,
            runtime,
            selected,
            updates,
            self.store.clone(),
        )
        .await?;
        let response = opened_execution(channel, &execution, workspace_read);
        executions.insert(channel.to_owned(), execution);
        Ok(response)
    }
}

fn opened_execution(channel: &str, execution: &Execution, workspace_read_requested: bool) -> Value {
    let mut response = json!({"channel":channel});
    if let Some(binding) = &execution.workspace_read {
        response["workspaceReadCommand"] = json!(binding.command());
    } else if workspace_read_requested {
        response["workspaceReadUnavailable"] = json!(true);
    }
    response
}
