use crate::workspace_read::file_uri_path;
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) const STATE: &str = "codex/sandbox-state";
pub(super) const LEGACY_STATE: &str = "codex/sandbox-state-meta";

// This is a strict read-only subset of the authoritative native profile.
// The accepted selectors add permissions only. Policies with any deny or
// unrecognized field require the native resolver and are unavailable here.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SandboxState {
    sandbox_cwd: String,
    permission_profile: Profile,
    #[serde(default, rename = "codexLinuxSandboxExe")]
    _codex_linux_sandbox_exe: Option<String>,
    #[serde(default)]
    use_legacy_landlock: bool,
    #[serde(default)]
    use_mxc: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "type", rename_all = "snake_case")]
enum Profile {
    Managed {
        file_system: FileSystem,
        #[serde(rename = "network")]
        _network: Network,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Network {
    Restricted,
    Enabled,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "type", rename_all = "snake_case")]
enum FileSystem {
    Restricted {
        entries: Vec<Entry>,
        #[serde(rename = "glob_scan_max_depth")]
        _glob_scan_max_depth: Option<std::num::NonZeroUsize>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: Selector,
    #[serde(rename = "access")]
    _access: PositiveAccess,
    missing_path_behavior: Option<MissingPathBehavior>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum PositiveAccess {
    Read,
    Write,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum MissingPathBehavior {
    Skip,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "type", rename_all = "snake_case")]
enum Selector {
    Path { path: String },
    Special { value: Special },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
enum Special {
    Root,
    Minimal,
    #[serde(alias = "current_working_directory")]
    ProjectRoots {
        #[serde(rename = "subpath")]
        _subpath: Option<String>,
    },
    Tmpdir,
    SlashTmp,
}

pub(super) fn permits(meta: &Value, root: &Path) -> bool {
    let state = meta.get(STATE).or_else(|| meta.get(LEGACY_STATE));
    let Some(state) =
        state.filter(|state| meta.get(LEGACY_STATE).is_none_or(|legacy| legacy == *state))
    else {
        return false;
    };
    let Ok(state) = SandboxState::deserialize(state) else {
        return false;
    };
    if state.use_mxc
        || state.use_legacy_landlock
        || file_uri_path(&state.sandbox_cwd).as_deref() != Some(root)
    {
        return false;
    }
    let Profile::Managed { file_system, .. } = state.permission_profile;
    let FileSystem::Restricted { entries, .. } = file_system;
    entries.iter().any(|entry| {
        entry.missing_path_behavior.is_none()
            && match &entry.path {
                Selector::Special {
                    value: Special::Root,
                } => true,
                Selector::Path { path } => {
                    // Literal exact-root grants are sufficient; do not infer permissions
                    // through parent paths, relative selectors or symlinks.
                    let candidate = if path.starts_with("file:") {
                        file_uri_path(path)
                    } else {
                        Some(PathBuf::from(path))
                    };
                    candidate.as_deref() == Some(root)
                }
                Selector::Special { .. } => false,
            }
    })
}

pub(super) fn native_session(meta: &Value) -> Option<&str> {
    let uuid_field = |value: &Value| {
        value
            .as_str()
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
    };
    let turn = meta.get("x-codex-turn-metadata")?;
    let parsed;
    let turn = if let Some(encoded) = turn.as_str() {
        parsed = serde_json::from_str(encoded).ok()?;
        &parsed
    } else {
        turn
    };
    let session = meta.get("sessionId")?;
    let thread = meta.get("threadId")?;
    let call = meta.get("callId")?.as_str()?;
    (uuid_field(session)
        && uuid_field(thread)
        && uuid_field(&turn["turn_id"])
        && &turn["session_id"] == session
        && &turn["thread_id"] == thread
        && !call.is_empty()
        && call.len() <= 256
        && !call.chars().any(char::is_control))
    .then(|| session.as_str())
    .flatten()
}
