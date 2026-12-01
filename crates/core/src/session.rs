use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub archived: bool,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionBinding {
    pub server_id: String,
    pub remote_identity: String,
    pub environment_id: String,
    pub codex_home: String,
    pub codex_version: String,
    pub execution_mode: String,
    pub revision: i64,
    pub session: Session,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionPreset {
    Workspace,
    FullAccess,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalsReviewer {
    User,
    AutoReview,
    GuardianSubagent,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SessionSettings {
    pub mode: Option<crate::goals::CollaborationMode>,
    pub model: Option<String>,
    pub effort: Option<String>,
    #[serde(
        default,
        deserialize_with = "nullable_service_tier",
        skip_serializing_if = "Option::is_none"
    )]
    pub service_tier: Option<Option<String>>,
    #[serde(default)]
    pub summary: Option<String>,
    pub permissions: Option<PermissionPreset>,
    pub reviewer: Option<ApprovalsReviewer>,
}

fn nullable_service_tier<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error> {
    Option::deserialize(deserializer).map(Some)
}

/// Review scope exposed by the desktop session action.
///
/// Base branches are resolved by the reviewer inside the session's bound
/// workspace; they must not be passed to app-server's `baseBranch` target,
/// which resolves Git state on the app-server host.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ReviewTarget {
    UncommittedChanges,
    BaseBranch { branch: String },
}

impl ReviewTarget {
    /// Validate a short branch name using Git's `check-ref-format --branch`
    /// rules. This checks syntax only; the reviewer resolves it in the remote
    /// workspace and reports a missing branch rather than falling back.
    pub fn has_valid_branch_name(&self) -> bool {
        let Self::BaseBranch { branch } = self else {
            return true;
        };
        valid_branch_name(branch)
    }
}

fn valid_branch_name(branch: &str) -> bool {
    if branch.is_empty()
        || branch.starts_with('-')
        || branch.contains("..")
        || branch.contains("@{")
        || branch.ends_with('.')
        || branch.starts_with('/')
        || branch.ends_with('/')
        || branch.contains("//")
        || branch
            .chars()
            .any(|ch| matches!(ch, '~' | '^' | ':' | '?' | '*' | '[' | '\\'))
        || branch.chars().any(|ch| ch == ' ' || ch.is_control())
    {
        return false;
    }
    branch
        .split('/')
        .all(|part| !part.starts_with('.') && !part.ends_with(".lock"))
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    AcceptOnce,
    Cancel,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEvent {
    SessionUpdated {
        session: Session,
    },
    ActivityChanged {
        activity: String,
        active_flags: Vec<String>,
    },
    UsageChanged {
        usage: crate::status::TokenUsage,
    },
    RateLimitsChanged {
        limits: Vec<crate::status::RateLimit>,
    },
    UserMessage {
        item_id: String,
        client_id: Option<String>,
        turn_id: String,
        text: String,
    },
    GoalChanged {
        goal: Option<crate::goals::Goal>,
    },
    PlanChanged {
        plan: crate::goals::Plan,
    },
    PlanMessage {
        item_id: String,
        turn_id: String,
        text: String,
        complete: bool,
    },
    ToolChanged {
        item: crate::desktop::ToolItem,
        turn_id: String,
    },
    SettingsChanged {
        settings: crate::desktop::ConfirmedSettings,
    },
    InteractionRequested {
        request_id: String,
        interaction: crate::desktop::Interaction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
        #[serde(default)]
        subagent: bool,
    },
    InteractionResolved {
        request_id: String,
    },
    Warning {
        message: String,
    },
    EnvironmentChanged {
        state: EnvironmentState,
    },
    Message {
        item_id: String,
        turn_id: String,
        phase: Option<String>,
        text: String,
        complete: bool,
        delivery: Option<String>,
        questions: Vec<AsyncQuestion>,
    },
    ToolOutput {
        item_id: String,
        turn_id: String,
        text: String,
    },
    McpToolProgress {
        thread_id: String,
        turn_id: String,
        item_id: String,
        message: String,
    },
    ApprovalRequested {
        request_id: String,
        description: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
        #[serde(default)]
        subagent: bool,
    },
    InteractionRequired {
        request_id: String,
        kind: String,
    },
    TurnStarted {
        id: String,
        timing: crate::status::TurnTiming,
    },
    TurnCompleted {
        id: String,
        timing: crate::status::TurnTiming,
        outcome: TurnOutcome,
    },
    Closed {
        reason: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum EnvironmentState {
    Ready,
    /// The owner disconnected this session's remote execution channel.
    Disconnected,
    Reconnecting {
        attempt: u32,
        max_attempts: u16,
        retry_in_ms: u64,
    },
    Recovering {
        reason: String,
    },
    ActionRequired {
        code: String,
        message: String,
    },
    Closed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TurnOutcome {
    Completed,
    Interrupted,
    Failed { message: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryPage {
    pub session: Session,
    pub turns: Vec<HistoryTurn>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryTurn {
    pub id: String,
    pub status: String,
    #[serde(default)]
    pub timing: crate::status::TurnTiming,
    pub items: Vec<HistoryItem>,
    #[serde(default)]
    pub items_before: bool,
}

/// A display projection; the native Codex history remains the source of truth.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryItem {
    pub id: String,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub sent_at: Option<i64>,
    #[serde(default)]
    pub phase: Option<String>,
    pub kind: String,
    pub text: String,
    #[serde(default)]
    pub delivery: Option<String>,
    #[serde(default)]
    pub questions: Vec<AsyncQuestion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<crate::desktop::ToolItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AsyncQuestion {
    pub title: String,
    #[serde(default)]
    pub options: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CachedSession {
    pub server_id: String,
    pub server: String,
    pub remote_identity: String,
    pub checked_at: i64,
    pub session: Session,
}

#[cfg(test)]
mod review_target_tests {
    use super::ReviewTarget;

    #[test]
    fn review_target_serde_matches_session_action_contract()
    -> Result<(), Box<dyn std::error::Error>> {
        for (target, expected) in [
            (
                ReviewTarget::UncommittedChanges,
                serde_json::json!({"type":"uncommitted_changes"}),
            ),
            (
                ReviewTarget::BaseBranch {
                    branch: "release/1.2".into(),
                },
                serde_json::json!({"type":"base_branch","branch":"release/1.2"}),
            ),
        ] {
            assert_eq!(serde_json::to_value(&target)?, expected);
            assert_eq!(serde_json::from_value::<ReviewTarget>(expected)?, target);
        }
        Ok(())
    }

    #[test]
    fn base_branch_uses_git_ref_syntax_rules() {
        for branch in ["main", "release/1.2", "feature/a;b", "quoted'name", "@"] {
            assert!(
                ReviewTarget::BaseBranch {
                    branch: branch.into()
                }
                .has_valid_branch_name(),
                "{branch}"
            );
        }
        for branch in [
            "",
            "-option",
            "feature//name",
            "../main",
            "feature..name",
            "feature~name",
            "feature^name",
            "feature:name",
            "feature?name",
            "feature*name",
            "feature[name",
            "feature\\name",
            "feature/@{1}",
            "feature/name.lock",
            "feature/.hidden",
            "feature/name.",
            "feature name",
            "feature\nname",
        ] {
            assert!(
                !ReviewTarget::BaseBranch {
                    branch: branch.into()
                }
                .has_valid_branch_name(),
                "{branch:?}"
            );
        }
    }
}
