use serde::{Deserialize, Serialize};

pub const REMOTE_SKILLS_CAPABILITY: &str = "remote-skills-v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteSkillScope {
    RemoteUser,
    RemoteWorkspace,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSkill {
    pub path: String,
    pub name: String,
    pub description: String,
    pub digest: String,
    pub scope: RemoteSkillScope,
}

#[derive(Default, Serialize, Deserialize)]
pub struct RemoteSkillsCatalog {
    pub skills: Vec<RemoteSkill>,
    pub warnings: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub struct RemoteUserConfig {
    pub path: String,
    pub config: Option<String>,
}
