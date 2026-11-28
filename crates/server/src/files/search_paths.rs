use super::{io, process};
use cap_std::fs::{Dir, File};
use std::{
    ffi::OsStr,
    io::{self as std_io, ErrorKind, Read},
    path::Path,
    process::Command,
    time::Instant,
};

const MAX_PATHS: usize = 20_000;
const PATH_BYTES: usize = 2 * 1024 * 1024;
const IGNORE_BYTES: u64 = 64 * 1024;

#[derive(Default)]
pub(super) struct Candidates {
    pub paths: Vec<String>,
    pub truncated: bool,
}

pub(super) fn ripgrep(workspace: &Path, deadline: Instant) -> std_io::Result<Option<Candidates>> {
    let Some(output) = process::capture(
        Command::new("rg").current_dir(workspace).args([
            "--no-config",
            "--files",
            "--null",
            "--sort",
            "path",
            "--hidden",
            "--no-require-git",
            "--no-ignore-parent",
            "--no-ignore-global",
            "--no-ignore-exclude",
            "--no-ignore-dot",
            "-g",
            "!.git",
            "-g",
            "!node_modules",
            "-g",
            "!target",
        ]),
        0,
        PATH_BYTES,
        deadline,
    )?
    else {
        return Ok(None);
    };
    if output
        .status
        .and_then(|status| status.code())
        .is_some_and(|code| code > 1)
    {
        // rg exits with an error on unreadable entries. Let the confined walker
        // skip those entries and surface other filesystem errors directly.
        return Ok(None);
    }
    let mut records = output.bytes.split(|byte| *byte == 0);
    // Discard any partial record at the output boundary.
    records.next_back();
    let mut paths: Vec<_> = records
        .filter_map(|record| std::str::from_utf8(record).ok())
        .filter(|path| !path.chars().any(char::is_control) && !path.split('/').any(skipped))
        .take(MAX_PATHS + 1)
        .map(str::to_owned)
        .collect();
    let truncated = output.status.is_none() || paths.len() > MAX_PATHS;
    paths.truncate(MAX_PATHS);
    Ok(Some(Candidates { paths, truncated }))
}

pub(super) fn fallback(root: &Dir, deadline: Instant) -> std_io::Result<Candidates> {
    let mut candidates = Candidates::default();
    walk(root, "", &mut Vec::new(), &mut candidates, &mut 0, deadline)?;
    Ok(candidates)
}

pub(super) fn optional_entry<T>(entry: std_io::Result<T>) -> std_io::Result<Option<T>> {
    match entry {
        Ok(value) => Ok(Some(value)),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::PermissionDenied | ErrorKind::NotFound
            ) || error.raw_os_error() == Some(nix::libc::ELOOP) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn walk(
    dir: &Dir,
    prefix: &str,
    rules: &mut Vec<Rule>,
    output: &mut Candidates,
    visited: &mut usize,
    deadline: Instant,
) -> std_io::Result<()> {
    let mut names = Vec::new();
    let Some(entries) = optional_entry(dir.entries())? else {
        return Ok(());
    };
    for entry in entries {
        *visited += 1;
        if *visited > MAX_PATHS || Instant::now() >= deadline {
            output.truncated = true;
            break;
        }
        let Some(entry) = optional_entry(entry)? else {
            continue;
        };
        if let Ok(name) = entry.file_name().into_string()
            && !skipped(&name)
            && !name.chars().any(char::is_control)
        {
            names.push(name);
        }
    }
    names.sort_unstable();
    let inherited = rules.len();
    rules.extend(ignore_rules(dir, prefix)?);
    for name in names {
        if Instant::now() >= deadline {
            output.truncated = true;
            break;
        }
        let Some(metadata) = optional_entry(dir.symlink_metadata(&name))? else {
            continue;
        };
        let path = format!("{prefix}{name}");
        if rules
            .iter()
            .rev()
            .find(|rule| rule.matches(&path, metadata.is_dir()))
            .is_some_and(|rule| !rule.keep)
        {
            continue;
        }
        if metadata.is_dir() {
            if prefix.matches('/').count() >= 128 || *visited > MAX_PATHS {
                output.truncated = true;
                continue;
            }
            let Some(child) = optional_entry(io::open_dir_nofollow(dir, OsStr::new(&name)))? else {
                continue;
            };
            walk(
                &child,
                &format!("{path}/"),
                rules,
                output,
                visited,
                deadline,
            )?;
        } else if metadata.is_file() {
            output.paths.push(path);
        }
    }
    rules.truncate(inherited);
    Ok(())
}

fn skipped(name: &str) -> bool {
    matches!(name, ".git" | "node_modules" | "target")
}

struct Rule {
    scope: String,
    pattern: String,
    anchored: bool,
    directory: bool,
    keep: bool,
}

impl Rule {
    fn matches(&self, path: &str, directory: bool) -> bool {
        (!self.directory || directory)
            && path.strip_prefix(&self.scope).is_some_and(|local| {
                let name = if self.anchored {
                    local
                } else {
                    basename(local)
                };
                super::search_glob::wildcard(&self.pattern, name)
            })
    }
}

fn ignore_rules(dir: &Dir, prefix: &str) -> std_io::Result<Vec<Rule>> {
    let Some(meta) = optional_entry(dir.symlink_metadata(".gitignore"))? else {
        return Ok(Vec::new());
    };
    if !meta.is_file() || meta.len() > IGNORE_BYTES {
        return Ok(Vec::new());
    }
    let mut bytes = Vec::new();
    let read = optional_entry(
        io::open_file_nofollow(dir, OsStr::new(".gitignore"))
            .and_then(|file| file.take(IGNORE_BYTES + 1).read_to_end(&mut bytes)),
    )?;
    if read.is_none() || bytes.len() as u64 > IGNORE_BYTES {
        return Ok(Vec::new());
    }
    Ok(String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(|line| {
            let line = line.trim_end_matches(' ');
            if line.is_empty() || line.starts_with('#') || line.len() > 512 {
                return None;
            }
            let keep = line.starts_with('!');
            let pattern = line.strip_prefix('!').unwrap_or(line);
            let directory = pattern.ends_with('/');
            let pattern = pattern.strip_suffix('/').unwrap_or(pattern);
            let anchored = pattern.contains('/');
            let pattern = pattern.strip_prefix('/').unwrap_or(pattern);
            Some(Rule {
                scope: prefix.into(),
                pattern: pattern.into(),
                anchored,
                directory,
                keep,
            })
        })
        .collect())
}

pub(super) fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub(super) fn open_candidate(root: &Dir, path: &Path) -> std::io::Result<Option<File>> {
    let name = path.file_name().ok_or_else(|| {
        std_io::Error::new(
            ErrorKind::InvalidInput,
            "workspace candidate has no file name",
        )
    })?;
    let mut dir = root.try_clone()?;
    for parent in path.parent().into_iter().flat_map(Path::iter) {
        let metadata = dir.symlink_metadata(parent)?;
        if !metadata.is_dir() {
            return Ok(None);
        }
        dir = io::open_dir_nofollow(&dir, parent)?;
    }
    if !dir.symlink_metadata(name)?.is_file() {
        return Ok(None);
    }
    io::open_file_nofollow(&dir, name).map(Some)
}
