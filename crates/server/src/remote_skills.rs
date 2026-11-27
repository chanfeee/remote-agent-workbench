use crate::{Checked, Result, config::canonical_directory};
use cap_std::fs::{Dir, OpenOptions, OpenOptionsExt};
use remote_codex_protocol::{
    Fault, RemoteSkill, RemoteSkillScope, RemoteSkillsCatalog, RemoteUserConfig,
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    io::{self, Read},
    path::{Path, PathBuf},
};

const MAX_SKILLS: usize = 128;
const MAX_ENTRIES: usize = 4096;
const MAX_SKILL_BYTES: u64 = 128 * 1024;
const MAX_CONFIG_BYTES: u64 = 256 * 1024;

pub(crate) async fn list(workspace: Option<&str>) -> Result<RemoteSkillsCatalog> {
    let workspace = match workspace {
        Some(path) => Some(canonical_directory(path).await?),
        None => None,
    };
    tokio::task::spawn_blocking(move || {
        let mut catalog = RemoteSkillsCatalog::default();
        let mut remaining = MAX_ENTRIES;
        if let Some(workspace) = workspace {
            scan(
                &Boundary::open(Path::new(&workspace))?,
                RemoteSkillScope::RemoteWorkspace,
                &mut catalog,
                &mut remaining,
            );
        }
        scan(
            &home()?,
            RemoteSkillScope::RemoteUser,
            &mut catalog,
            &mut remaining,
        );
        if remaining == 0 || catalog.skills.len() == MAX_SKILLS {
            warn(&mut catalog, Path::new("skills"), "discovery limit reached");
        }
        Ok(catalog)
    })
    .await
    .checked("REMOTE_SKILLS", "skill discovery stopped")?
}

pub(crate) async fn user_config() -> Result<RemoteUserConfig> {
    tokio::task::spawn_blocking(|| {
        let home = home()?;
        let config_path = home
            .resolve(Path::new(".codex"))
            .and_then(|directory| match directory {
                Some(directory) => home.resolve(&directory.join("config.toml")),
                None => Ok(None),
            });
        let config = match config_path.checked(
            "REMOTE_USER_CONFIG",
            "remote user config is inaccessible or escapes the home directory",
        )? {
            Some(actual) => Some(home.read(&actual, MAX_CONFIG_BYTES).checked(
                "REMOTE_USER_CONFIG",
                "remote user config must be a regular UTF-8 file up to 256 KiB",
            )?),
            None => None,
        };
        Ok(RemoteUserConfig {
            path: home
                .path
                .to_str()
                .ok_or_else(|| Fault::new("REMOTE_USER_CONFIG", "remote home is not UTF-8"))?
                .to_owned(),
            config,
        })
    })
    .await
    .checked("REMOTE_USER_CONFIG", "remote user config read stopped")?
}

fn home() -> Result<Boundary> {
    let home = std::env::var_os("HOME")
        .filter(|path| Path::new(path).is_absolute())
        .ok_or_else(|| Fault::new("REMOTE_HOME", "remote HOME must be an absolute directory"))?;
    Boundary::open(Path::new(&home))
}

// Read through the directory capability even after resolving links so a changed
// path component cannot redirect a read outside the selected boundary.
struct Boundary {
    path: PathBuf,
    dir: Dir,
}

impl Boundary {
    fn open(path: &Path) -> Result<Self> {
        let path = path
            .canonicalize()
            .checked("REMOTE_SKILLS", "cannot resolve skill boundary")?;
        let dir = Dir::open_ambient_dir(&path, cap_std::ambient_authority())
            .checked("REMOTE_SKILLS", "cannot open skill boundary")?;
        Ok(Self { path, dir })
    }

    fn resolve(&self, path: &Path) -> io::Result<Option<PathBuf>> {
        match self.dir.symlink_metadata(path) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
        let actual = self.path.join(path).canonicalize()?;
        let relative = actual.strip_prefix(&self.path).map_err(|_| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "path escapes discovery boundary",
            )
        })?;
        Ok(Some(if relative.as_os_str().is_empty() {
            ".".into()
        } else {
            relative.into()
        }))
    }

    fn read(&self, path: &Path, limit: u64) -> io::Result<String> {
        let file = self.dir.open_with(
            path,
            OpenOptions::new()
                .read(true)
                .custom_flags(nix::libc::O_NONBLOCK),
        )?;
        let metadata = file.metadata()?;
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "file is too large or not regular",
            )
        };
        if !metadata.is_file() || metadata.len() > limit {
            return Err(invalid());
        }
        let mut contents = String::new();
        file.take(limit + 1).read_to_string(&mut contents)?;
        if contents.len() as u64 > limit {
            return Err(invalid());
        }
        Ok(contents)
    }
}

fn scan(
    boundary: &Boundary,
    scope: RemoteSkillScope,
    catalog: &mut RemoteSkillsCatalog,
    remaining: &mut usize,
) {
    let mut visited = HashSet::new();
    let mut recorded = HashSet::new();
    for root in [".codex", ".agents"] {
        let root = Path::new(root);
        let Some(root) = resolve(boundary, root, catalog) else {
            continue;
        };
        let mut queue = vec![root.join("skills")];
        while let Some(path) = queue.pop() {
            if catalog.skills.len() == MAX_SKILLS {
                return;
            }
            let Some(dir) = resolve(boundary, &path, catalog) else {
                continue;
            };
            match boundary.dir.metadata(&dir) {
                Ok(meta) if meta.is_dir() => {}
                Ok(_) => continue,
                Err(error) => {
                    warn(catalog, &boundary.path.join(&path), &error.to_string());
                    continue;
                }
            }
            if !visited.insert(dir.clone()) {
                continue;
            }
            let manifest = dir.join("SKILL.md");
            if let Some(actual) = resolve(boundary, &manifest, catalog) {
                if recorded.insert(actual.clone()) {
                    match read_skill(boundary, &actual, scope) {
                        Ok(skill) => catalog.skills.push(skill),
                        Err(error) => {
                            warn(catalog, &boundary.path.join(&manifest), &error.to_string())
                        }
                    }
                }
                continue;
            }
            match children(boundary, &dir, remaining) {
                Ok(entries) => queue.extend(entries.into_iter().rev()),
                Err(error) => warn(catalog, &boundary.path.join(&path), &error.to_string()),
            }
        }
    }
}

fn children(boundary: &Boundary, dir: &Path, remaining: &mut usize) -> io::Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    for entry in boundary.dir.read_dir(dir)?.take(*remaining) {
        *remaining -= 1;
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() || kind.is_symlink() {
            let name = entry.file_name();
            if name != "SKILL.md" {
                dirs.push(dir.join(name));
            }
        }
    }
    dirs.sort();
    Ok(dirs)
}

fn resolve(boundary: &Boundary, path: &Path, catalog: &mut RemoteSkillsCatalog) -> Option<PathBuf> {
    match boundary.resolve(path) {
        Ok(path) => path,
        Err(error) => {
            warn(catalog, &boundary.path.join(path), &error.to_string());
            None
        }
    }
}

fn warn(catalog: &mut RemoteSkillsCatalog, path: &Path, reason: &str) {
    if catalog.warnings.len() < MAX_SKILLS {
        let path: String = path.to_string_lossy().chars().take(512).collect();
        catalog.warnings.push(format!("{path}: {reason}"));
    }
}

fn read_skill(
    boundary: &Boundary,
    actual: &Path,
    scope: RemoteSkillScope,
) -> io::Result<RemoteSkill> {
    let text = boundary.read(actual, MAX_SKILL_BYTES)?;
    let absolute = boundary.path.join(actual);
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid skill frontmatter or path",
        )
    };
    let path = absolute
        .to_str()
        .filter(|path| !path.chars().any(char::is_control))
        .ok_or_else(invalid)?;
    let (name, description) = metadata(&text).ok_or_else(invalid)?;
    Ok(RemoteSkill {
        path: path.into(),
        name,
        description,
        digest: format!("{:x}", Sha256::digest(text.as_bytes())),
        scope,
    })
}

fn metadata(text: &str) -> Option<(String, String)> {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    let mut lines = lines.peekable();
    let mut name = None;
    let mut description = String::new();
    while let Some(line) = lines.next() {
        if matches!(line.trim_end(), "---" | "...") {
            return Some((name?, description));
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match key {
            "name" => {
                let value = scalar(value);
                if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
                    return None;
                }
                name = Some(value);
            }
            "description" => {
                let value = value.trim();
                if value.starts_with(['>', '|']) {
                    let mut parts = Vec::new();
                    while let Some(line) = lines
                        .next_if(|line| line.is_empty() || line.starts_with(char::is_whitespace))
                    {
                        parts.push(line.trim());
                    }
                    description = parts.join(if value.starts_with('|') { "\n" } else { " " });
                } else {
                    description = scalar(value);
                }
                description = description.trim().chars().take(1024).collect();
            }
            _ => {}
        }
    }
    None
}

fn scalar(value: &str) -> String {
    let value = value.trim();
    if let Some(value) = value
        .strip_prefix('\'')
        .and_then(|value| value.strip_suffix('\''))
    {
        value.replace("''", "'")
    } else if value.starts_with('"') {
        serde_json::from_str(value).unwrap_or_else(|_| value.trim_matches('"').into())
    } else {
        value.split(" #").next().unwrap_or(value).trim_end().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn discovery_reads_manifests_and_skips_escaping_or_broken_links()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let workspace = tempfile::tempdir()?;
        let exterior = tempfile::tempdir()?;
        let root = workspace.path().join(".agents/skills");
        fs::create_dir_all(root.join("group/valid"))?;
        fs::write(
            root.join("group/valid/SKILL.md"),
            "---\nname: valid\ndescription: >\n  First line\n  second line\n---\nPrivate instructions.",
        )?;
        fs::write(
            exterior.path().join("SKILL.md"),
            "---\nname: outside\n---\n",
        )?;
        symlink(exterior.path(), root.join("outside"))?;
        symlink(root.join("absent"), root.join("broken"))?;
        symlink(root.join("group/valid"), root.join("alias"))?;
        let mut catalog = RemoteSkillsCatalog::default();
        let boundary = Boundary::open(workspace.path())?;
        let mut remaining = MAX_ENTRIES;
        scan(
            &boundary,
            RemoteSkillScope::RemoteWorkspace,
            &mut catalog,
            &mut remaining,
        );
        assert_eq!(catalog.skills.len(), 1);
        let skill = &catalog.skills[0];
        assert_eq!(skill.name, "valid");
        assert_eq!(skill.description, "First line second line");
        assert_eq!(skill.scope, RemoteSkillScope::RemoteWorkspace);
        assert_eq!(
            Path::new(&skill.path),
            root.join("group/valid/SKILL.md").canonicalize()?
        );
        assert_eq!(catalog.warnings.len(), 2);
        Ok(())
    }
}
