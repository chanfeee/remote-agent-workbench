use super::routing::{ExtensionRules, SkillRoute, remote_skills, supported, valid_skill_path};
use crate::progress::{PrepareEvent, PrepareStage, TransferKind, TransferProgress};
use crate::{
    ClientError, Result,
    protocol::{Fault, RemoteSkill, RemoteSkillScope, RemoteSkillsCatalog, Request, SkillFile},
    remote::Remote,
};
use remote_codex_adapter::thread::Codex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

/// Maps session Skill paths to verified assets in the selected environment.
#[derive(Clone, Default)]
pub(crate) struct SkillMap {
    mappings: BTreeMap<String, String>,
    digests: BTreeMap<String, String>,
    remote: BTreeMap<String, RemoteSkill>,
    disabled: BTreeSet<PathBuf>,
}

pub(crate) struct SkillSelection<'a> {
    pub(crate) workspace: &'a str,
    pub(crate) rules: &'a ExtensionRules,
    pub(crate) sync_by_default: bool,
}

struct Bundle {
    root: PathBuf,
    files: Vec<SkillFile>,
    digest: String,
}

impl SkillMap {
    pub(crate) async fn prepare(
        engine: &Codex,
        remote: &Remote,
        home: &Path,
        progress: &(dyn Fn(PrepareEvent) + Send + Sync),
        expected: Option<&Self>,
        selection: SkillSelection<'_>,
    ) -> Result<Self> {
        progress(PrepareEvent::Stage(PrepareStage::PrepareSkills));
        let mut map = Self::default();
        let catalog = if supported(&remote.identity) {
            remote_skills(remote, Some(selection.workspace)).await?
        } else {
            RemoteSkillsCatalog::default()
        };
        for warning in catalog.warnings {
            eprintln!("Remote Skill discovery: {}", json!(warning));
        }
        for skill in catalog.skills {
            if matches!(
                selection.rules.skills.get(&skill.name),
                None | Some(SkillRoute::Remote)
            ) {
                let entry = map.remote.entry(skill.name.clone());
                match entry {
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        entry.insert(skill);
                    }
                    std::collections::btree_map::Entry::Occupied(mut entry)
                        if entry.get().scope == RemoteSkillScope::RemoteUser
                            && skill.scope == RemoteSkillScope::RemoteWorkspace =>
                    {
                        entry.insert(skill);
                    }
                    _ => {}
                }
            }
        }
        if expected.is_some_and(|previous| previous.remote != map.remote) {
            return Err(Fault::new(
                "SKILLS_CHANGED",
                "Remote Skill instructions changed. Reopen this session to use the current catalog.",
            ).into());
        }
        if map.remote.is_empty() && selection.rules.skills.is_empty() && !selection.sync_by_default
        {
            return Ok(map);
        }
        let mut selected = Vec::new();
        for item in local_skills(engine, home).await? {
            match selection.rules.skills.get(&item.name) {
                Some(SkillRoute::Remote | SkillRoute::Off) => {
                    map.disabled.insert(item.path);
                }
                None if map.remote.contains_key(&item.name) => {
                    map.disabled.insert(item.path);
                }
                Some(SkillRoute::LocalSync) if item.enabled => selected.push(item.path),
                None if item.enabled && selection.sync_by_default => selected.push(item.path),
                _ => {}
            }
        }
        let bundles = scan(selected, expected)?;
        for (path, bundle) in bundles {
            let Bundle {
                root,
                files,
                digest,
            } = bundle;
            let prepared = remote
                .call(Request::PrepareSkill {
                    digest: digest.clone(),
                    files: files.clone(),
                })
                .await?;
            let destination = prepared["path"]
                .as_str()
                .ok_or(ClientError::RemoteResponse)?;
            let installed = if prepared["ready"] == true {
                destination.to_owned()
            } else {
                progress(PrepareEvent::Stage(PrepareStage::PrepareSkills));
                let total = files.iter().map(|f| f.size).sum();
                let mut completed = 0;
                for file in &files {
                    remote
                        .ssh
                        .upload(
                            &remote.server.endpoint,
                            &root.join(&file.path),
                            &format!("{destination}/{}", file.path),
                            |bytes, _| {
                                progress(PrepareEvent::Transfer(TransferProgress {
                                    kind: TransferKind::Upload,
                                    transferred_bytes: completed + bytes,
                                    total_bytes: Some(total),
                                }))
                            },
                        )
                        .await?;
                    completed += file.size;
                }
                let result = remote
                    .call(Request::CommitSkill {
                        stage: prepared["stage"]
                            .as_str()
                            .ok_or(ClientError::RemoteResponse)?
                            .into(),
                        digest: digest.clone(),
                    })
                    .await?;
                result["path"]
                    .as_str()
                    .ok_or(ClientError::RemoteResponse)?
                    .into()
            };
            map.mappings
                .insert(path.clone(), format!("{installed}/SKILL.md"));
            map.digests.insert(path, digest);
        }
        Ok(map)
    }

    pub(crate) fn remote_entries(&self) -> impl Iterator<Item = &RemoteSkill> {
        self.remote.values()
    }

    pub(crate) fn allows_local(&self, path: &Path) -> bool {
        !self.disabled.contains(path)
    }

    pub(crate) fn mappings(&self) -> &BTreeMap<String, String> {
        &self.mappings
    }

    pub(crate) fn instructions(&self) -> String {
        let mut instructions = String::new();
        if !self.remote.is_empty() {
            let catalog: Vec<_> = self
                .remote
                .values()
                .map(|skill| {
                    json!({
                        "name": skill.name, "description": skill.description, "path": skill.path,
                    })
                })
                .collect();
            instructions.push_str(&format!(
                "Remote Skill catalog (metadata). If a skill matches the task, read its SKILL.md using the remote path and resolve its scripts and assets relative to that file on the remote host.\n{}\n",
                json!(catalog)
            ));
        }
        if !self.mappings.is_empty() {
            let mappings = self
                .mappings
                .iter()
                .map(|(local, remote)| format!("{} => {}", json!(local), json!(remote)))
                .collect::<Vec<_>>()
                .join("\n");
            instructions.push_str(&format!(
                "Local Skill resources prepared for this session are available in the remote environment. These mappings do not enable Skills; Codex controls the enabled catalog. For instructions and scripts from these skills, resolve relative resources against the corresponding remote directory. Do not install dependencies implicitly.\n{mappings}"
            ));
        }
        instructions
    }

    pub(crate) fn local_override(
        &self,
        home: &Path,
        already_disabled: &BTreeSet<PathBuf>,
    ) -> Result<Option<Value>> {
        if self.disabled.is_empty() {
            return Ok(None);
        }
        let disabled = already_disabled.union(&self.disabled).cloned().collect();
        let config = super::mcp::local_config(home)?;
        Ok(Some(serde_json::to_value(disabled_skill_settings(
            &config, &disabled,
        ))?))
    }
}

pub(crate) struct LocalSkill {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    pub(crate) enabled: bool,
}

pub(crate) async fn local_skills(engine: &Codex, home: &Path) -> Result<Vec<LocalSkill>> {
    Ok(engine
        .skills(home)
        .await?
        .into_iter()
        .filter_map(|item| {
            let path = PathBuf::from(item["path"].as_str()?);
            let name = item["name"].as_str()?;
            valid_skill_path(&path).then(|| LocalSkill {
                path,
                name: name.into(),
                enabled: item["enabled"] != false,
            })
        })
        .collect())
}

pub(crate) fn disabled_skill_settings(
    config: &toml::Value,
    disabled: &BTreeSet<PathBuf>,
) -> Vec<toml::Value> {
    let mut entries = config
        .get("skills")
        .and_then(|value| value.get("config"))
        .and_then(toml::Value::as_array)
        .cloned()
        .unwrap_or_default();
    entries.retain(|entry| {
        !entry
            .get("path")
            .and_then(toml::Value::as_str)
            .is_some_and(|path| disabled.contains(Path::new(path)))
    });
    for path in disabled {
        entries.push(toml::Value::Table(toml::map::Map::from_iter([
            (
                "path".into(),
                toml::Value::String(path.to_string_lossy().into_owned()),
            ),
            ("enabled".into(), toml::Value::Boolean(false)),
        ])));
    }
    entries
}

// Validate every bound resource locally before preparing any remote uploads.
fn scan(paths: Vec<PathBuf>, expected: Option<&SkillMap>) -> Result<BTreeMap<String, Bundle>> {
    let mut paths: BTreeSet<PathBuf> = paths.into_iter().collect();
    // Plugin discovery can finish after skills/list has returned. Retain
    // resources already referenced by this session even if a fresh catalog
    // temporarily omits them; Codex still controls which Skills are enabled.
    if let Some(expected) = expected {
        paths.extend(expected.digests.keys().map(PathBuf::from));
    }
    let mut bundles = BTreeMap::new();
    for path in paths {
        if !path.is_absolute() {
            continue;
        }
        let Some(root) = path.parent() else {
            continue;
        };
        let symlinked = [root, path.as_path()].into_iter().any(|part| {
            std::fs::symlink_metadata(part)
                .is_ok_and(|meta| remote_codex_platform::fs::is_link(&meta))
        });
        if symlinked {
            report_symlink(&path);
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let root = root.canonicalize()?;
        let files = match manifest(&root) {
            Ok(files) => files,
            Err(error) if error.code() == "SKILL_SYMLINK" => {
                report_symlink(&path);
                continue;
            }
            Err(error) => return Err(error),
        };
        let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&files)?));
        bundles.insert(
            path.to_string_lossy().into_owned(),
            Bundle {
                root,
                files,
                digest,
            },
        );
    }
    if let Some(expected) = expected {
        for (path, digest) in &expected.digests {
            if bundles
                .get(path)
                .is_none_or(|bundle| &bundle.digest != digest)
            {
                return Err(remote_codex_protocol::Fault::new(
                    "SKILLS_CHANGED",
                    &format!(
                        "previously prepared Skill resources changed or became unavailable at {}; exit and resume this session to apply the current resources",
                        json!(path)
                    ),
                )
                .into());
            }
        }
    }
    Ok(bundles)
}

fn report_symlink(path: &Path) {
    eprintln!(
        "Skipped local Skill {} because it contains a symbolic link.",
        json!(path)
    );
}

fn manifest(root: &Path) -> Result<Vec<SkillFile>> {
    let mut stack = vec![root.to_path_buf()];
    let mut files = Vec::new();
    let mut total = 0;
    while let Some(directory) = stack.pop() {
        for entry in std::fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path)?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if excluded(&name) {
                continue;
            }
            // Symlinked resources are not copied, including links within the root:
            // the bundle's behavior must not depend on a link changing mid-upload.
            if remote_codex_platform::fs::is_link(&metadata) {
                return Err(Fault::new("SKILL_SYMLINK", "Skill contains a symbolic link").into());
            }
            if metadata.is_dir() {
                stack.push(path);
                if stack.len() > 500 {
                    return Err(ClientError::Argument("Skill directory is too large"));
                }
                continue;
            }
            if !metadata.is_file() {
                return Err(ClientError::Argument(
                    "Skill contains a non-regular resource",
                ));
            }
            total += metadata.len();
            if total > 16 * 1024 * 1024 || files.len() >= 500 {
                return Err(ClientError::Argument("Skill exceeds 16 MiB or 500 files"));
            }
            let bytes = std::fs::read(&path)?;
            let relative = remote_codex_platform::fs::relative_posix(
                path.strip_prefix(root)
                    .map_err(|_| ClientError::PrivatePath)?,
            )?;
            files.push(SkillFile {
                path: relative,
                size: bytes.len() as u64,
                sha256: format!("{:x}", Sha256::digest(bytes)),
                executable: remote_codex_platform::fs::mode(&metadata) & 0o111 != 0,
            });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn excluded(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | "node_modules"
            | "target"
            | "__pycache__"
            | "auth.json"
            | "credentials.json"
            | ".DS_Store"
    ) || name.starts_with(".env")
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
}

#[cfg(test)]
mod tests;
