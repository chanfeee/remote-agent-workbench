use super::{Client, ExtensionSelection, LocalExtensions, local_extensions};
use crate::{
    ClientError, Result,
    extensions::{
        mcp::{read_project, read_user, remote_definitions},
        routing::{
            ExtensionRouteChange, ExtensionScope, ScopedExtensionRules, remote_skills, supported,
        },
    },
};
use remote_codex_protocol::{RemoteSkillScope, Request};
use serde::Serialize;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionSource {
    Local,
    RemoteUser,
    RemoteWorkspace,
}

#[derive(Serialize)]
pub struct ExtensionEntry {
    pub name: String,
    pub source: ExtensionSource,
    pub enabled: bool,
    pub path: Option<String>,
    pub description: Option<String>,
}

#[derive(Serialize)]
pub struct ExtensionCatalog {
    pub local: LocalExtensions,
    pub mcp: Vec<ExtensionEntry>,
    pub skills: Vec<ExtensionEntry>,
    pub rules: ScopedExtensionRules,
    pub warnings: Vec<String>,
}

impl Client {
    pub async fn extension_catalog(
        &self,
        server: Option<&str>,
        workspace: Option<&str>,
    ) -> Result<ExtensionCatalog> {
        if workspace.is_some() && server.is_none() {
            return Err(ClientError::Argument(
                "Workspace extension settings require a server.",
            ));
        }
        let selection = self
            .0
            .options
            .local_extensions
            .as_deref()
            .map(local_extensions::load)
            .transpose()?
            .unwrap_or_else(|| ExtensionSelection {
                disabled_mcp: Default::default(),
                disabled_skills: Default::default(),
            });
        let (local, mut catalog) = tokio::try_join!(
            self.discover_local_extensions(selection),
            self.remote_extension_catalog(server, workspace),
        )?;
        catalog
            .mcp
            .extend(local.mcp.iter().map(|entry| ExtensionEntry {
                name: entry.name.clone(),
                source: ExtensionSource::Local,
                enabled: entry.enabled_in_codex,
                path: None,
                description: None,
            }));
        catalog.skills.extend(local.skills.iter().map(|entry| {
            ExtensionEntry {
                name: entry.name.clone(),
                source: ExtensionSource::Local,
                enabled: entry.enabled_in_codex
                    && !local
                        .selection
                        .disabled_skills
                        .contains(std::path::Path::new(&entry.id)),
                path: Some(entry.id.clone()),
                description: None,
            }
        }));
        Ok(ExtensionCatalog {
            local,
            mcp: catalog.mcp,
            skills: catalog.skills,
            rules: catalog.rules,
            warnings: catalog.warnings,
        })
    }

    pub async fn save_extension_routes(
        &self,
        scope: ExtensionScope,
        changes: &[ExtensionRouteChange],
    ) -> Result<()> {
        let state = &self.0;
        let (server, path) = match scope {
            ExtensionScope::Global => (None, None),
            ExtensionScope::Server { server } => {
                (Some(state.store.find_connection(&server).await?.id), None)
            }
            ExtensionScope::Workspace { server, path } => {
                let remote = state
                    .connect(state.store.find_connection(&server).await?)
                    .await?;
                let workspace = remote.call(Request::Workspace { path }).await?;
                let path = workspace["path"]
                    .as_str()
                    .ok_or(ClientError::RemoteResponse)?;
                (Some(remote.server.id.clone()), Some(path.to_owned()))
            }
        };
        state
            .store
            .save_extension_rules(server.as_deref(), path.as_deref(), changes)
            .await
    }

    async fn remote_extension_catalog(
        &self,
        server: Option<&str>,
        workspace: Option<&str>,
    ) -> Result<RemoteCatalog> {
        let mut catalog = RemoteCatalog::default();
        let store = &self.0.store;
        let Some(server) = server else {
            catalog.rules = store.extension_rules(None, None).await?;
            return Ok(catalog);
        };
        let remote = self.0.connect(store.find_connection(server).await?).await?;
        let mut canonical_workspace = None;
        if supported(&remote.identity) {
            let (skills, user, project) = tokio::try_join!(
                remote_skills(&remote, workspace),
                read_user(&remote),
                async {
                    match workspace {
                        Some(path) => Ok(Some(read_project(&remote, path).await?)),
                        None => Ok(None),
                    }
                },
            )?;
            catalog.warnings = skills.warnings;
            catalog.skills = skills
                .skills
                .into_iter()
                .map(|skill| ExtensionEntry {
                    name: skill.name,
                    source: match skill.scope {
                        RemoteSkillScope::RemoteUser => ExtensionSource::RemoteUser,
                        RemoteSkillScope::RemoteWorkspace => ExtensionSource::RemoteWorkspace,
                    },
                    enabled: true,
                    path: Some(skill.path),
                    description: Some(skill.description),
                })
                .collect();
            catalog.mcp = catalog_mcp(user.config.as_deref(), ExtensionSource::RemoteUser)?;
            if let Some(project) = project {
                catalog.mcp.extend(catalog_mcp(
                    project.config.as_deref(),
                    ExtensionSource::RemoteWorkspace,
                )?);
                canonical_workspace = Some(project.path);
            }
        } else {
            catalog.warnings.push(
                "Reconnect after active work finishes to enable remote Skill and MCP discovery."
                    .into(),
            );
        }
        catalog.rules = store
            .extension_rules(
                Some(&remote.server.id),
                canonical_workspace.as_deref().or(workspace),
            )
            .await?;
        Ok(catalog)
    }
}

#[derive(Default)]
struct RemoteCatalog {
    mcp: Vec<ExtensionEntry>,
    skills: Vec<ExtensionEntry>,
    rules: ScopedExtensionRules,
    warnings: Vec<String>,
}

fn catalog_mcp(text: Option<&str>, source: ExtensionSource) -> Result<Vec<ExtensionEntry>> {
    Ok(remote_definitions(text)?
        .into_iter()
        .map(|(name, settings)| ExtensionEntry {
            name,
            source,
            enabled: settings["enabled"] != false,
            path: None,
            description: None,
        })
        .collect())
}
