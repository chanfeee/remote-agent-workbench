use super::Client;
use crate::{
    ClientError, Result,
    extensions::{
        mcp::{local_config, local_definitions},
        routing::{valid_mcp_name, valid_skill_path},
        skills::{disabled_skill_settings, local_skills},
    },
    local::codex_home,
};
use remote_codex_adapter::{program::Launch, thread::Codex};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Deserialize, Serialize)]
pub struct ExtensionSelection {
    pub disabled_mcp: BTreeSet<String>,
    pub disabled_skills: BTreeSet<PathBuf>,
}

impl Default for ExtensionSelection {
    fn default() -> Self {
        Self {
            disabled_mcp: BTreeSet::from(["remote-workbench".into()]),
            disabled_skills: BTreeSet::new(),
        }
    }
}

#[derive(Serialize)]
pub struct LocalExtensions {
    pub(super) mcp: Vec<Extension>,
    pub(super) skills: Vec<Extension>,
    pub(super) selection: ExtensionSelection,
}

#[derive(Serialize)]
pub(super) struct Extension {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) enabled_in_codex: bool,
}

impl Client {
    pub async fn local_extensions(&self) -> Result<LocalExtensions> {
        let path = self
            .0
            .options
            .local_extensions
            .as_deref()
            .ok_or(unavailable())?;
        self.discover_local_extensions(load(path)?).await
    }

    pub(super) async fn discover_local_extensions(
        &self,
        selection: ExtensionSelection,
    ) -> Result<LocalExtensions> {
        let home = codex_home()?;
        let config = local_config(&home)?;
        let mcp: Vec<_> = local_definitions(&config)?
            .into_iter()
            .flatten()
            .filter(|(name, _)| valid_mcp_name(name))
            .map(|(name, definition)| Extension {
                id: name.clone(),
                name: name.clone(),
                enabled_in_codex: definition.get("enabled").and_then(toml::Value::as_bool)
                    != Some(false),
            })
            .collect();
        let mut launch = self.0.base_program().await?;
        // Listing Skills does not require connecting the user's MCP servers.
        launch
            .config_overrides
            .extend(mcp.iter().map(|entry| mcp_override(&entry.id)));
        let codex = Codex::start(&launch, &home).await?;
        let skills = local_skills(&codex, &home).await;
        codex.shutdown().await;
        let mut entries = BTreeMap::new();
        for item in skills? {
            let id = item.path.to_string_lossy().into_owned();
            entries.insert(
                id.clone(),
                Extension {
                    id,
                    name: item.name,
                    enabled_in_codex: item.enabled,
                },
            );
        }
        Ok(LocalExtensions {
            mcp,
            skills: entries.into_values().collect(),
            selection,
        })
    }

    pub fn save_local_extensions(&self, selection: &ExtensionSelection) -> Result<()> {
        let path = self
            .0
            .options
            .local_extensions
            .as_deref()
            .ok_or(unavailable())?;
        selection.validate()?;
        let parent = path.parent().ok_or_else(unavailable)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(file.as_file_mut(), selection)?;
        file.as_file().sync_all()?;
        file.persist(path).map_err(|error| error.error)?;
        Ok(())
    }
}

pub(super) fn apply(path: &Path, launch: &mut Launch) -> Result<()> {
    let selection = load(path)?;
    if selection.disabled_mcp.is_empty() && selection.disabled_skills.is_empty() {
        return Ok(());
    }
    let config = local_config(&codex_home()?)?;
    apply_selection(selection, &config, launch)
}

fn apply_selection(
    selection: ExtensionSelection,
    config: &toml::Value,
    launch: &mut Launch,
) -> Result<()> {
    launch.config_overrides.extend(
        selection
            .disabled_mcp
            .iter()
            .filter(|name| {
                config
                    .get("mcp_servers")
                    .and_then(|value| value.get(name.as_str()))
                    .is_some()
            })
            .map(|name| mcp_override(name)),
    );
    launch.disabled_mcp = selection.disabled_mcp;
    if !selection.disabled_skills.is_empty() {
        let entries = disabled_skill_settings(config, &selection.disabled_skills);
        launch.disabled_skills = selection.disabled_skills;
        let mut value = String::new();
        entries
            .serialize(toml::ser::ValueSerializer::new(&mut value))
            .map_err(|_| ClientError::Argument("cannot build the local Skill settings"))?;
        launch
            .config_overrides
            .push(format!("skills.config={value}"));
    }
    Ok(())
}

impl ExtensionSelection {
    fn validate(&self) -> Result<()> {
        if !self.disabled_mcp.iter().all(|name| valid_mcp_name(name))
            || !self
                .disabled_skills
                .iter()
                .all(|path| valid_skill_path(path))
        {
            return Err(ClientError::Argument(
                "Invalid local MCP name or Skill path.",
            ));
        }
        Ok(())
    }
}

pub(super) fn load(path: &Path) -> Result<ExtensionSelection> {
    match std::fs::read(path) {
        Ok(data) => {
            let selection: ExtensionSelection = serde_json::from_slice(&data)?;
            selection.validate()?;
            Ok(selection)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(ExtensionSelection::default())
        }
        Err(error) => Err(error.into()),
    }
}

fn mcp_override(name: &str) -> String {
    format!("mcp_servers.{name}.enabled=false")
}

fn unavailable() -> ClientError {
    ClientError::Argument("Local extension selection requires desktop preferences.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_selection_disables_existing_extensions_and_keeps_native_skill_preferences()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let home = tempfile::tempdir()?;
        let selection_path = home.path().join("local-extensions.json");
        let mut selection = load(&selection_path)?;
        assert!(selection.disabled_mcp.contains("remote-workbench"));
        selection.disabled_mcp.insert("removed".into());
        selection
            .disabled_skills
            .insert("/skills/with spaces/SKILL.md".into());
        let config = toml::from_str(
            r#"
            [mcp_servers.remote-workbench]
            command = "workbench"
            [mcp_servers.keep]
            command = "keep"
            [[skills.config]]
            path = "/skills/disabled/SKILL.md"
            enabled = false
            [[skills.config]]
            path = "/skills/with spaces/SKILL.md"
            enabled = true
        "#,
        )?;
        let mut launch = Launch::new("codex");
        apply_selection(selection, &config, &mut launch)?;
        assert_eq!(
            launch.config_overrides[0],
            "mcp_servers.remote-workbench.enabled=false"
        );
        assert_eq!(launch.config_overrides.len(), 2);
        let skills: toml::Value = toml::from_str(&launch.config_overrides[1])?;
        let entries = skills["skills"]["config"]
            .as_array()
            .ok_or("missing skills")?;
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0]["path"].as_str(),
            Some("/skills/disabled/SKILL.md")
        );
        assert_eq!(
            entries[1]["path"].as_str(),
            Some("/skills/with spaces/SKILL.md")
        );
        assert!(
            entries
                .iter()
                .all(|entry| entry["enabled"].as_bool() == Some(false))
        );
        assert_eq!(
            config["skills"]["config"][1]["enabled"].as_bool(),
            Some(true)
        );
        Ok(())
    }
}
