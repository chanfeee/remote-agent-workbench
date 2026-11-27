use crate::{ClientError, Result, remote::Remote};
use remote_codex_protocol::{Fault, Hello, REMOTE_SKILLS_CAPABILITY, RemoteSkillsCatalog, Request};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpRoute {
    Local,
    Remote,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillRoute {
    Remote,
    LocalSync,
    Off,
}

#[derive(Clone, Default, Debug, Serialize)]
pub struct ExtensionRules {
    pub mcp: BTreeMap<String, McpRoute>,
    pub skills: BTreeMap<String, SkillRoute>,
}

#[derive(Default, Serialize)]
pub struct ScopedExtensionRules {
    pub global: ExtensionRules,
    pub server: ExtensionRules,
    pub workspace: ExtensionRules,
}

impl ScopedExtensionRules {
    pub(crate) fn effective(mut self) -> ExtensionRules {
        self.global.mcp.extend(self.server.mcp);
        self.global.mcp.extend(self.workspace.mcp);
        self.global.skills.extend(self.server.skills);
        self.global.skills.extend(self.workspace.skills);
        self.global
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExtensionScope {
    Global,
    Server { server: String },
    Workspace { server: String, path: String },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExtensionRouteChange {
    Mcp {
        name: String,
        route: Option<McpRoute>,
    },
    Skill {
        name: String,
        route: Option<SkillRoute>,
    },
}

pub(crate) fn supported(identity: &Hello) -> bool {
    identity
        .capabilities
        .iter()
        .any(|capability| capability == REMOTE_SKILLS_CAPABILITY)
}

pub(crate) fn require_capability(remote: &Remote) -> Result<()> {
    if supported(&remote.identity) {
        Ok(())
    } else {
        Err(Fault::new(
            "SERVICE_UPDATE_REQUIRED",
            "Reconnect after active work finishes to enable remote Skill and MCP discovery.",
        )
        .into())
    }
}

pub(crate) async fn remote_skills(
    remote: &Remote,
    workspace: Option<&str>,
) -> Result<RemoteSkillsCatalog> {
    require_capability(remote)?;
    Ok(serde_json::from_value(
        remote
            .call(Request::ListRemoteSkills {
                workspace: workspace.map(str::to_owned),
            })
            .await?,
    )?)
}

pub(crate) fn valid_mcp_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

pub(crate) fn valid_skill_path(path: &Path) -> bool {
    path.is_absolute()
        && path.file_name().is_some_and(|name| name == "SKILL.md")
        && path
            .to_str()
            .is_some_and(|text| !text.chars().any(char::is_control))
}

impl ExtensionRouteChange {
    pub(crate) fn validate(&self) -> Result<()> {
        let valid = match self {
            Self::Mcp { name, .. } => valid_mcp_name(name),
            Self::Skill { name, .. } => {
                !name.trim().is_empty() && name.len() <= 256 && !name.chars().any(char::is_control)
            }
        };
        if valid {
            Ok(())
        } else {
            Err(ClientError::Argument("Invalid MCP or Skill name."))
        }
    }
}
