use crate::Result;
use remote_codex_protocol::{AGENT_WORKSPACE_READ_COMMAND, ExecutionCommand, Fault};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
mod helper;

#[derive(Clone)]
pub(crate) struct LaunchBinding {
    root: PathBuf,
    nonce: String,
    device: u64,
    inode: u64,
}

impl LaunchBinding {
    pub(crate) fn new(root: &Path) -> Result<Self> {
        #[cfg(target_os = "linux")]
        {
            if root == Path::new("/")
                || std::env::var_os("HOME").is_some_and(|home| {
                    Path::new(&home) == root
                        || std::fs::canonicalize(home).ok().as_deref() == Some(root)
                })
            {
                return Err(unavailable());
            }
            let (device, inode) = helper::root_identity(&helper::open_root(root)?)?;
            Ok(Self {
                root: root.to_owned(),
                nonce: uuid::Uuid::new_v4().simple().to_string(),
                device,
                inode,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = root;
            Err(unavailable())
        }
    }

    pub(crate) fn command(&self) -> ExecutionCommand {
        ExecutionCommand {
            argv: vec![AGENT_WORKSPACE_READ_COMMAND.to_owned(), self.nonce.clone()],
            cwd: self.root.to_string_lossy().into_owned(),
        }
    }

    pub(crate) fn authorize(
        binding: Option<&Self>,
        message: &Value,
        separately_authorized: bool,
    ) -> Result<Option<Value>> {
        let params = &message["params"];
        if message["method"] != "process/start"
            || params.pointer("/argv/0").and_then(Value::as_str)
                != Some(AGENT_WORKSPACE_READ_COMMAND)
        {
            return Ok(None);
        }
        let binding = binding.ok_or_else(unavailable)?;
        let cwd = params["cwd"].as_str().and_then(file_uri_path);
        let native_mcp = params["processId"]
            .as_str()
            .and_then(|id| id.strip_prefix("mcp-stdio-"))
            .is_some_and(|index| !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()));
        let native_metadata = params["metadata"].is_null()
            || params["metadata"].as_object().is_some_and(|metadata| {
                metadata.keys().all(|key| {
                    matches!(key.as_str(), "threadId" | "toolCallId") && metadata[key].is_null()
                })
            });
        if separately_authorized
            || message.get("id").is_none()
            || !native_mcp
            || !native_metadata
            || params["argv"] != json!([AGENT_WORKSPACE_READ_COMMAND, binding.nonce])
            || cwd.as_deref() != Some(binding.root.as_path())
            || params["tty"] != false
            || params["pipeStdin"] != true
            || ![
                "sandbox",
                "shellSnapshot",
                "arg0",
                "managedNetwork",
                "networkProxy",
            ]
            .into_iter()
            .all(|field| params[field].is_null())
            || !params["env"].as_object().is_some_and(|env| env.is_empty())
        {
            return Err(unavailable());
        }

        let mut launch = message.clone();
        // Pin the executing service image, independent of workspace files, PATH and upgrades.
        launch["params"]["argv"] = json!([
            format!("/proc/{}/exe", std::process::id()),
            "workspace-read-helper",
            binding.root,
            binding.device.to_string(),
            binding.inode.to_string(),
        ]);
        launch["params"]["envPolicy"] = json!({
            "inherit":"none","ignoreDefaultExcludes":false,"exclude":[],"set":{},"includeOnly":[]
        });
        Ok(Some(launch))
    }
}

fn file_uri_path(value: &str) -> Option<PathBuf> {
    let uri = url::Url::parse(value).ok()?;
    if uri.scheme() != "file"
        || uri.host().is_some()
        || !uri.username().is_empty()
        || uri.password().is_some()
        || uri.query().is_some()
        || uri.fragment().is_some()
    {
        return None;
    }
    uri.to_file_path().ok()
}

pub(crate) fn unavailable() -> Fault {
    Fault::new(
        "WORKSPACE_READ_UNAVAILABLE",
        "Workspace reading requires a supported native MCP execution scope",
    )
}

pub async fn run_helper(root: &Path, device: u64, inode: u64) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        helper::run(root, (device, inode)).await
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (root, device, inode);
        Err(unavailable())
    }
}

#[cfg(test)]
mod tests;
