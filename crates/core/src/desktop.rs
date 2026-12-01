use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelOption {
    pub id: String,
    pub name: String,
    pub description: String,
    pub efforts: Vec<String>,
    pub default_effort: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub service_tiers: Vec<ServiceTierOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_service_tier: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServiceTierOption {
    pub id: String,
    pub name: String,
    pub description: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AccountStatus {
    pub logged_in: bool,
    pub email: Option<String>,
    pub plan: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConfirmedSettings {
    pub mode: crate::goals::CollaborationMode,
    pub model: String,
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_effort: Option<String>,
    /// Native sandbox access; approval policy is independent.
    pub full_access: bool,
    pub approval_policy: String,
    pub reviewer: String,
}
/// Read-only preview; an opened native thread remains authoritative.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionDefaults {
    pub settings: ConfirmedSettings,
    pub models: Vec<ModelOption>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolItem {
    pub id: String,
    pub kind: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_files: Vec<ToolReadFile>,
    pub output: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_source: Option<ToolOutputSource>,
    pub status: String,
    pub changes: Vec<FileChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<ToolLink>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolReadFile {
    pub name: String,
    pub path: String,
}

/// Locates a persisted item within a bounded native history page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolOutputSource {
    pub session: String,
    pub turn: String,
    pub cursor: Option<String>,
    pub item: String,
}

#[derive(Debug, Serialize)]
pub struct ToolOutputChunk {
    pub text: String,
    pub next_offset: Option<usize>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolLink {
    pub title: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub diff: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InputField {
    pub id: String,
    pub label: String,
    pub description: String,
    pub kind: String,
    pub required: bool,
    pub choices: Vec<String>,
    pub secret: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Interaction {
    Questions {
        fields: Vec<InputField>,
    },
    McpForm {
        server: String,
        message: String,
        fields: Vec<InputField>,
    },
    McpUrl {
        server: String,
        message: String,
        url: String,
    },
    Permissions {
        reason: Option<String>,
        cwd: Option<String>,
        environment: Option<String>,
        filesystem: Vec<PermissionPath>,
        filesystem_omitted: usize,
        glob_scan_max_depth: Option<String>,
        network: PermissionNetwork,
        network_scope_unrecognized: bool,
        unrecognized: bool,
    },
    Unsupported {
        message: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PermissionPath {
    pub access: PermissionAccess,
    pub kind: PermissionPathKind,
    pub target: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionAccess {
    Read,
    Write,
    Deny,
    Unrecognized,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionPathKind {
    Path,
    Glob,
    Special,
    Unrecognized,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionNetwork {
    Absent,
    Unspecified,
    Enabled,
    Disabled,
    Unrecognized,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InteractionAnswer {
    pub action: InteractionDecision,
    #[serde(default)]
    pub values: BTreeMap<String, String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InteractionDecision {
    Accept,
    Decline,
    Cancel,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct McpStatus {
    pub name: String,
    pub status: String,
    pub authentication: String,
    pub tools: usize,
}

/// Volatile controls restored after an event receiver falls behind.
#[derive(Clone, Debug, serde::Serialize)]
pub struct SessionSnapshot {
    pub status: crate::status::SessionStatus,
    pub current_turn: Option<crate::status::TurnState>,
    pub goal: Option<crate::goals::Goal>,
    pub plan: Option<crate::goals::Plan>,
    pub settings: ConfirmedSettings,
    pub environment: crate::session::EnvironmentState,
    pub turn: Option<String>,
    pub pending: Vec<crate::session::SessionEvent>,
    pub closed: bool,
}

/// A bounded, in-memory summary of a recently completed automatic review denial.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuardianDeniedAction {
    pub review_id: String,
    pub target_item_id: String,
    pub turn_id: String,
    pub received_at_ms: i64,
    pub risk_level: String,
    pub user_authorization: String,
    pub rationale: String,
    pub action_kind: String,
    pub action_summary: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct RevertedSession {
    pub history: crate::session::HistoryPage,
    pub snapshot: SessionSnapshot,
}
