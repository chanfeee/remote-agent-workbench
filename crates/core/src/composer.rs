//! References selected explicitly in a message composer.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogKind {
    Skills,
    Mentions,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceKind {
    Skill,
    App,
    Plugin,
    Subagent,
    Thread,
    Resource,
    Tab,
    Host,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct ComposerReference {
    pub kind: ReferenceKind,
    pub name: String,
    pub path: String,
}

#[derive(Default, Serialize)]
pub struct ComposerCatalog {
    pub items: Vec<ComposerReference>,
    pub warnings: Vec<String>,
}
