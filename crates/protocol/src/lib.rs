mod approval;
pub mod codec;
mod files;
mod models;
mod service;
mod session_sync;
mod skills;
pub mod transfer;
pub use files::*;

pub use approval::*;
pub use models::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use service::*;
pub use session_sync::*;
pub use skills::*;

pub const VERSION: u32 = 4;
pub const MAX_FRAME: usize = 2 * 1024 * 1024;
pub const BACKGROUND_JOBS_CAPABILITY: &str = "background-jobs-v1";
pub const SANDBOXED_CHANNEL_CAPABILITY: &str = "sandboxed-execution-channel-v1";
pub const SHELL_CHANGES_CAPABILITY: &str = "shell-file-changes-v1";
pub const AGENT_WORKSPACE_READ_CAPABILITY: &str = "agent-workspace-read-v1";
pub const AGENT_WORKSPACE_READ_COMMAND: &str = "/__raw_internal__/read-workspace-file";

#[derive(Serialize, Deserialize)]
pub struct Call {
    pub protocol: u32,
    pub id: String,
    pub profile: String,
    pub expected_identity: Option<String>,
    pub request: Request,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum Request {
    Transfer {
        workspace: String,
        expected_root: Option<transfer::RootIdentity>,
    },
    WorkspaceFiles {
        workspace: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_root: Option<transfer::RootIdentity>,
        operation: FileRequest,
    },
    WorkspaceText {
        workspace: String,
        expected_root: transfer::RootIdentity,
        path: String,
    },
    Hello,
    PrepareUpdate,
    StopForUpdate,
    Configure(RemoteConfig),
    Workspace {
        path: String,
    },
    ProjectConfig {
        path: String,
    },
    ListRemoteSkills {
        workspace: Option<String>,
    },
    RemoteUserConfig,
    ListSyncedSessions {
        sync_dir: Option<String>,
        workspace: Option<String>,
    },
    BeginSyncPush {
        sync_dir: Option<String>,
        manifest: SyncedSessionManifest,
        expected_revision: Option<u64>,
    },
    WriteSyncChunk {
        token: String,
        offset: u64,
        bytes: Vec<u8>,
    },
    CommitSyncPush {
        token: String,
    },
    CancelSyncPush {
        token: String,
    },
    ReadSyncChunk {
        sync_dir: Option<String>,
        session_id: String,
        offset: u64,
        expected_revision: Option<u64>,
    },
    PrepareSkill {
        digest: String,
        files: Vec<SkillFile>,
    },
    CommitSkill {
        stage: String,
        digest: String,
    },
    OpenExecution {
        channel: String,
        runtime: ExecutionRuntime,
        revision: i64,
        mcp: Vec<ExecutionCommand>,
    },
    /// Keep sandbox checks enabled for this channel under an unrestricted default.
    OpenSandboxedExecution {
        channel: String,
        runtime: ExecutionRuntime,
        revision: i64,
        mcp: Vec<ExecutionCommand>,
    },
    /// Limit optional command diff collection to the selected conversation workspace.
    OpenWorkspaceExecution {
        channel: String,
        runtime: ExecutionRuntime,
        revision: i64,
        mcp: Vec<ExecutionCommand>,
        workspace: String,
        require_sandbox: bool,
    },
    /// Open an execution with a private native MCP launch binding.
    OpenAgentWorkspaceExecution {
        channel: String,
        runtime: ExecutionRuntime,
        revision: i64,
        mcp: Vec<ExecutionCommand>,
        workspace: String,
        require_sandbox: bool,
    },
    AttachExecution {
        channel: String,
        after: i64,
    },
    InspectExecution {
        channel: String,
    },
    DetachExecution {
        channel: String,
    },
    Jobs {
        thread: Option<String>,
    },
    JobsPage {
        thread: Option<String>,
        state: Option<String>,
        limit: Option<u32>,
        cursor: Option<String>,
    },
    JobOutput {
        id: String,
        after: i64,
    },
    CancelJob {
        id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fault {
    pub code: String,
    pub message: String,
    pub outcome_unknown: bool,
}

impl Fault {
    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            outcome_unknown: false,
        }
    }
    pub fn unknown(message: &str) -> Self {
        Self {
            code: "OPERATION_OUTCOME_UNKNOWN".into(),
            message: message.into(),
            outcome_unknown: true,
        }
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for Fault {}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Frame {
    Result(Value),
    Error(Fault),
    Event {
        cursor: i64,
        message: Value,
    },
    Heartbeat,
    Execute {
        operation: String,
        message: Value,
        /// Resubmitted automatically after attaching to the durable event stream.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        replay: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval: Option<Box<CommandApproval>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        permissions: Option<Box<SessionPermissions>>,
    },
    Ack {
        cursor: i64,
    },
    Detach,
}
