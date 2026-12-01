use super::{ComposerCatalog, ComposerReference, ReferenceKind};
use crate::Result;
use std::{collections::BTreeSet, fs, io::ErrorKind, path::Path};

/// The Codex process runs locally. Its account-scoped role definitions are
/// resolved against CODEX_HOME, never against a same-named local project path.
pub(super) fn discover(home: &Path) -> Result<ComposerCatalog> {
    let base = crate::extensions::mcp::local_config(home)?;
    if base
        .get("features")
        .and_then(|f| f.get("multi_agent"))
        .and_then(toml::Value::as_bool)
        == Some(false)
    {
        return Ok(ComposerCatalog::default());
    }
    // Codex provides these roles even when there are no user-defined role files.
    let mut names: BTreeSet<String> = ["default", "worker", "explorer"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    if let Some(agents) = base.get("agents").and_then(toml::Value::as_table) {
        names.extend(agents.iter().filter_map(|(key, entry)| {
            entry
                .as_table()
                .filter(|v| v.contains_key("config_file") || v.contains_key("description"))
                .map(|_| key.clone())
        }));
    }
    let entries = match fs::read_dir(home.join("agents")) {
        Ok(v) => Some(v),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let mut warnings = Vec::new();
    for entry in entries.into_iter().flatten() {
        let e = entry?;
        if !e.file_type()?.is_file() || e.path().extension().is_none_or(|x| x != "toml") {
            continue;
        }
        let config =
            match fs::read_to_string(e.path()).map(|text| toml::from_str::<toml::Value>(&text)) {
                Ok(Ok(config)) => config,
                _ => {
                    warnings.push(format!(
                        "Cannot load subagent role {}.",
                        e.file_name().to_string_lossy()
                    ));
                    continue;
                }
            };
        if let Some(name) = config.get("name").and_then(toml::Value::as_str) {
            names.insert(name.to_owned());
        }
    }
    let items = names
        .into_iter()
        .filter(|n| {
            !n.is_empty()
                && n.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
        .map(|name| ComposerReference {
            kind: ReferenceKind::Subagent,
            path: format!("subagent://{name}"),
            name,
        })
        .collect();
    Ok(ComposerCatalog { items, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn declared_role_names_respect_account_feature_and_configuration() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("agents");
        fs::create_dir(&dir)?;
        fs::write(
            dir.join("filename.toml"),
            "name='screen_reader'\ndescription='Checks accessibility'\n",
        )?;
        fs::write(
            root.path().join("config.toml"),
            "[agents.reviewer]\ndescription='Read changes'\n",
        )?;
        fs::write(dir.join("incomplete.toml"), "not a role = [")?;
        let catalog = discover(root.path())?;
        assert_eq!(catalog.warnings.len(), 1);
        let roles = catalog.items;
        assert!(roles.iter().any(|r| r.path == "subagent://explorer"));
        assert!(roles.iter().any(|r| r.path == "subagent://screen_reader"));
        assert!(roles.iter().any(|r| r.path == "subagent://reviewer"));
        fs::write(
            root.path().join("config.toml"),
            "[features]\nmulti_agent=false\n",
        )?;
        assert!(discover(root.path())?.items.is_empty());
        Ok(())
    }
}
