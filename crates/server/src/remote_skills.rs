use crate::{Checked, Result, config::canonical_directory, paths::home_path};
use cap_std::fs::{Dir, OpenOptions, OpenOptionsExt};
use remote_codex_protocol::{
    Fault, RemoteSkill, RemoteSkillScope, RemoteSkillsCatalog, RemoteUserConfig,
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt as _,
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
            &Boundary::open(&home_path()?)?,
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
    tokio::task::spawn_blocking(|| read_user_config(&home_path()?))
        .await
        .checked("REMOTE_USER_CONFIG", "remote user config read stopped")?
}

fn read_user_config(home: &Path) -> Result<RemoteUserConfig> {
    const CODE: &str = "REMOTE_USER_CONFIG";
    let home = home
        .canonicalize()
        .checked(CODE, "cannot resolve remote home")?;
    let path = home
        .to_str()
        .ok_or_else(|| Fault::new(CODE, "remote home is not UTF-8"))?
        .to_owned();
    let config = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NONBLOCK)
        .open(home.join(".codex/config.toml"))
    {
        Ok(file) => Some(read_text(file, MAX_CONFIG_BYTES).checked(
            CODE,
            "remote user config must be a regular UTF-8 file up to 256 KiB",
        )?),
        Err(error) => match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => None,
            _ => return Err(Fault::new(CODE, "cannot open remote user config")),
        },
    };
    Ok(RemoteUserConfig { path, config })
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
        Self::open_canonical(path).checked("REMOTE_SKILLS", "cannot open skill boundary")
    }

    fn open_canonical(path: PathBuf) -> io::Result<Self> {
        let dir = Dir::open_ambient_dir(&path, cap_std::ambient_authority())?;
        Ok(Self { path, dir })
    }

    fn canonical_entry(&self, path: &Path) -> io::Result<Option<PathBuf>> {
        match self.dir.symlink_metadata(path) {
            Ok(_) => self.path.join(path).canonicalize().map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn relative(&self, actual: &Path) -> io::Result<PathBuf> {
        let relative = actual.strip_prefix(&self.path).map_err(|_| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "path escapes discovery boundary",
            )
        })?;
        Ok(if relative.as_os_str().is_empty() {
            ".".into()
        } else {
            relative.into()
        })
    }

    fn skills_root(
        &self,
        path: &Path,
        scope: RemoteSkillScope,
    ) -> io::Result<Option<(Option<Self>, PathBuf)>> {
        let Some(actual) = self.canonical_entry(path)? else {
            return Ok(None);
        };
        match self.relative(&actual) {
            Ok(root) => {
                let skills = root.join("skills");
                if scope == RemoteSkillScope::RemoteUser
                    && self.dir.symlink_metadata(path)?.is_dir()
                    && let Some(target) = self.canonical_entry(&skills)?
                    && !target.starts_with(&self.path)
                {
                    return Ok(Some((Some(Self::open_canonical(target)?), ".".into())));
                }
                Ok(Some((None, skills)))
            }
            Err(_) if scope == RemoteSkillScope::RemoteUser => {
                Ok(Some((Some(Self::open_canonical(actual)?), "skills".into())))
            }
            Err(error) => Err(error),
        }
    }
}

fn read_text(file: fs::File, limit: u64) -> io::Result<String> {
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
        let Some((external, skills)) =
            warn_on_error(boundary, root, catalog, boundary.skills_root(root, scope))
        else {
            continue;
        };
        let boundary = external.as_ref().unwrap_or(boundary);
        let mut queue = vec![skills];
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
            if !visited.insert((boundary.path.clone(), dir.clone())) {
                continue;
            }
            let manifest = dir.join("SKILL.md");
            if let Some(actual) = resolve(boundary, &manifest, catalog) {
                if recorded.insert(boundary.path.join(&actual)) {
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
    let entry = boundary
        .canonical_entry(path)
        .and_then(|actual| actual.map(|actual| boundary.relative(&actual)).transpose());
    warn_on_error(boundary, path, catalog, entry)
}

fn warn_on_error<T>(
    boundary: &Boundary,
    path: &Path,
    catalog: &mut RemoteSkillsCatalog,
    entry: io::Result<Option<T>>,
) -> Option<T> {
    match entry {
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
    let file = boundary.dir.open_with(
        actual,
        OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NONBLOCK),
    )?;
    let text = read_text(file.into_std(), MAX_SKILL_BYTES)?;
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
    use std::os::unix::fs::symlink;
    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn discover(path: &Path, scope: RemoteSkillScope) -> Result<RemoteSkillsCatalog> {
        let mut catalog = RemoteSkillsCatalog::default();
        let mut remaining = MAX_ENTRIES;
        scan(&Boundary::open(path)?, scope, &mut catalog, &mut remaining);
        Ok(catalog)
    }

    #[test]
    fn user_config_follows_external_directory_and_file_links() -> TestResult {
        let home = tempfile::tempdir()?;
        let exterior = tempfile::tempdir()?;
        let alias = exterior.path().join("home");
        symlink(home.path(), &alias)?;
        let codex = home.path().join(".codex");
        let config = exterior.path().join("config.toml");
        fs::write(&config, "model = 'test'\n")?;
        symlink(exterior.path(), &codex)?;
        let settings = read_user_config(&alias)?;
        assert_eq!(Path::new(&settings.path), home.path().canonicalize()?);
        assert_eq!(settings.config.as_deref(), Some("model = 'test'\n"));

        fs::remove_file(&codex)?;
        fs::create_dir(&codex)?;
        symlink(config, codex.join("config.toml"))?;
        assert_eq!(read_user_config(&alias)?.config, settings.config);
        Ok(())
    }

    #[test]
    fn missing_or_dangling_user_config_is_absent() -> TestResult {
        let home = tempfile::tempdir()?;
        let codex = home.path().join(".codex");
        let missing = home.path().join("missing");
        assert_eq!(read_user_config(home.path())?.config, None);
        symlink(&missing, &codex)?;
        assert_eq!(read_user_config(home.path())?.config, None);
        fs::remove_file(&codex)?;
        fs::write(&codex, "file instead of directory")?;
        assert_eq!(read_user_config(home.path())?.config, None);
        fs::remove_file(&codex)?;
        fs::create_dir(&codex)?;
        assert_eq!(read_user_config(home.path())?.config, None);
        symlink(missing, codex.join("config.toml"))?;
        assert_eq!(read_user_config(home.path())?.config, None);
        Ok(())
    }

    #[test]
    fn user_config_rejects_invalid_files() -> TestResult {
        let home = tempfile::tempdir()?;
        let path = home.path().join(".codex/config.toml");
        fs::create_dir_all(&path)?;
        let invalid = || {
            assert!(
                matches!(read_user_config(home.path()), Err(fault) if fault.code == "REMOTE_USER_CONFIG")
            );
        };
        invalid();
        fs::remove_dir(&path)?;
        fs::write(&path, [0xff])?;
        invalid();
        fs::write(&path, vec![b'x'; MAX_CONFIG_BYTES as usize + 1])?;
        invalid();
        Ok(())
    }

    #[test]
    fn user_discovery_confines_external_skill_roots() -> TestResult {
        let home = tempfile::tempdir()?;
        let exterior = tempfile::tempdir()?;
        let skills = exterior.path().join("skills");
        let manifest = skills.join("valid/SKILL.md");
        fs::create_dir_all(skills.join("valid"))?;
        fs::write(&manifest, "---\nname: valid\n---\n")?;
        let private = exterior.path().join("private");
        fs::create_dir(&private)?;
        fs::write(private.join("SKILL.md"), "---\nname: private\n---\n")?;
        for root in [".codex", ".agents"] {
            symlink(exterior.path(), home.path().join(root))?;
        }
        let check = |warnings| -> TestResult {
            let catalog = discover(home.path(), RemoteSkillScope::RemoteUser)?;
            assert_eq!(catalog.skills.len(), 1);
            assert_eq!(catalog.skills[0].scope, RemoteSkillScope::RemoteUser);
            assert_eq!(Path::new(&catalog.skills[0].path), manifest.canonicalize()?);
            assert_eq!(catalog.warnings.len(), warnings);
            Ok(())
        };
        check(0)?;
        for root in [".codex", ".agents"].map(|name| home.path().join(name)) {
            fs::remove_file(&root)?;
            fs::create_dir(&root)?;
            symlink(&skills, root.join("skills"))?;
        }
        symlink(private, skills.join("escape"))?;
        check(1)
    }

    #[test]
    fn discovery_reads_manifests_and_skips_escaping_or_broken_links() -> TestResult {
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
        fs::create_dir(workspace.path().join(".codex"))?;
        symlink(exterior.path(), workspace.path().join(".codex/skills"))?;
        symlink(root.join("absent"), root.join("broken"))?;
        symlink(root.join("group/valid"), root.join("alias"))?;
        let catalog = discover(workspace.path(), RemoteSkillScope::RemoteWorkspace)?;
        assert_eq!(catalog.skills.len(), 1);
        let skill = &catalog.skills[0];
        assert_eq!(skill.name, "valid");
        assert_eq!(skill.description, "First line second line");
        assert_eq!(skill.scope, RemoteSkillScope::RemoteWorkspace);
        assert_eq!(
            Path::new(&skill.path),
            root.join("group/valid/SKILL.md").canonicalize()?
        );
        assert_eq!(catalog.warnings.len(), 3);
        Ok(())
    }
}
