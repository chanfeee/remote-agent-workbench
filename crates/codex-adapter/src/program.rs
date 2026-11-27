use remote_codex_protocol::Fault;
#[cfg(unix)]
mod desktop_path;
#[cfg(windows)]
#[path = "program/windows_path.rs"]
mod desktop_path;
mod probe;
mod schema;
pub use probe::{Program, inspect};
use std::{collections::BTreeSet, ffi::OsString, path::PathBuf, process::Command};

/// Local process settings, kept separate from the inspected executable identity.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Launch {
    pub path: PathBuf,
    pub search_path: Option<OsString>,
    pub disabled_mcp: BTreeSet<String>,
    pub disabled_skills: BTreeSet<PathBuf>,
    pub config_overrides: Vec<String>,
}

impl Launch {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            ..Self::default()
        }
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(&self.path);
        #[cfg(windows)]
        remote_codex_platform::process::hide_console(&mut command);
        if let Some(path) = &self.search_path {
            command.env("PATH", path);
        }
        if let Some(directory) = self
            .path
            .parent()
            .filter(|directory| !directory.as_os_str().is_empty() && directory.is_dir())
        {
            let inherited = if self.search_path.is_none() {
                std::env::var_os("PATH")
            } else {
                None
            };
            let search_path = self.search_path.as_ref().or(inherited.as_ref());
            let paths = || search_path.into_iter().flat_map(std::env::split_paths);
            // A directory containing a PATH separator cannot be added to PATH.
            if !paths().any(|path| path == directory)
                && let Ok(path) =
                    std::env::join_paths(std::iter::once(directory.to_path_buf()).chain(paths()))
            {
                command.env("PATH", path);
            }
        }
        command
    }
}

/// Uses only the user's installation. Detection never installs a second Codex.
pub async fn discover() -> Result<Launch, Fault> {
    discover_with_path(None).await
}

async fn discover_with_path(search_path: Option<OsString>) -> Result<Launch, Fault> {
    let path = search_path
        .clone()
        .or_else(|| std::env::var_os("PATH"))
        .ok_or_else(missing)?;
    let candidates: Vec<_> = std::env::split_paths(&path)
        .map(|directory| directory.join(if cfg!(windows) { "codex.exe" } else { "codex" }))
        .collect();
    #[cfg(windows)]
    let candidates: Vec<_> = candidates
        .into_iter()
        .chain(desktop_path::candidates())
        .collect();
    let program = candidates
        .into_iter()
        .find(|program| program.is_file())
        .ok_or_else(missing)?;
    validate(Launch {
        path: std::path::absolute(program).map_err(|_| missing())?,
        search_path,
        ..Launch::default()
    })
    .await
}

pub async fn discover_desktop(selected: Option<PathBuf>) -> Result<Launch, Fault> {
    let search_path = desktop_path::get().await;
    if let Some(path) = selected {
        return validate(Launch {
            path,
            search_path,
            ..Launch::default()
        })
        .await;
    }
    match discover_with_path(search_path.clone()).await {
        Ok(path) => return Ok(path),
        Err(error) if error.code != "CODEX_NOT_FOUND" => return Err(error),
        Err(_) => {}
    }
    // Standard installation locations still work when shell discovery fails
    // or the installer has not added Codex to PATH.
    #[cfg(unix)]
    let mut candidates = vec![
        PathBuf::from("/opt/homebrew/bin/codex"),
        PathBuf::from("/usr/local/bin/codex"),
    ];
    #[cfg(unix)]
    if let Some(home) = std::env::var_os("HOME") {
        candidates.insert(0, PathBuf::from(home).join(".local/bin/codex"));
    }
    #[cfg(windows)]
    let candidates = desktop_path::candidates();
    let path = candidates
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(missing)?;
    validate(Launch {
        path,
        search_path,
        ..Launch::default()
    })
    .await
}

pub async fn validate(program: Launch) -> Result<Launch, Fault> {
    inspect(&program).await?;
    Ok(program)
}

fn missing() -> Fault {
    Fault::new(
        "CODEX_NOT_FOUND",
        "install Codex on this computer and make codex available in PATH",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, ffi::OsStr};

    #[test]
    fn launch_adds_its_directory_to_path_only_when_missing()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let bin = root.path().join("launcher bin");
        std::fs::create_dir(&bin)?;
        let first = root.path().join("first");
        let last = root.path().join("last");
        let mut launch = Launch::new(bin.join("codex"));
        for (input, expected) in [
            (vec![&first, &last], vec![&bin, &first, &last]),
            (vec![&first, &bin, &last], vec![&first, &bin, &last]),
        ] {
            launch.search_path = Some(env::join_paths(input)?);
            let command = launch.command();
            let path = command
                .get_envs()
                .find(|(key, _)| *key == OsStr::new("PATH"))
                .and_then(|(_, value)| value)
                .ok_or("PATH missing from command")?;
            assert_eq!(path, env::join_paths(expected)?);
        }
        Ok(())
    }
}
