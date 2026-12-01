use super::{io, process};
use crate::{Checked, Result};
use cap_std::fs::Dir;
use remote_codex_protocol::{Fault, GitDiffPage, GitStatusEntry, GitStatusReport};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const STATUS_BYTES: usize = 256 * 1024;
const STATUS_ENTRIES: usize = 1000;
const DIFF_BYTES: usize = 128 * 1024;

fn command(workspace: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(workspace)
        .args(["--no-optional-locks", "--literal-pathspecs"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_EXTERNAL_DIFF")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "core.fsmonitor")
        .env("GIT_CONFIG_VALUE_0", "false");
    command
}

fn run(command: &mut Command, offset: u64, limit: usize) -> Result<Option<process::Output>> {
    process::capture(
        command,
        offset,
        limit,
        Instant::now() + Duration::from_secs(2),
    )
    .checked("FILE_GIT", "Cannot run Git in this workspace.")
}

fn workspace(path: &str) -> Result<Option<PathBuf>> {
    let path = std::fs::canonicalize(path).checked("FILE_GIT", "Cannot resolve the workspace.")?;
    let result = run(
        command(&path).args(["rev-parse", "--is-inside-work-tree"]),
        0,
        32,
    )?;
    match result {
        Some(output) if output.status.is_none() => {
            Err(Fault::new("FILE_GIT", "Git did not respond in time."))
        }
        Some(output)
            if output.status.is_some_and(|status| status.success())
                && output.bytes == b"true\n" =>
        {
            Ok(Some(path))
        }
        _ => Ok(None),
    }
}

pub(super) fn status(path: &str) -> Result<GitStatusReport> {
    let mut report = GitStatusReport {
        available: false,
        branch: None,
        entries: Vec::new(),
        truncated: false,
    };
    let Some(path) = workspace(path)? else {
        return Ok(report);
    };
    let Some(output) = run(
        command(&path).args([
            "status",
            "--porcelain=v1",
            "-z",
            "--branch",
            "--untracked-files=all",
            "--no-renames",
            "--",
            ".",
        ]),
        0,
        STATUS_BYTES,
    )?
    else {
        return Ok(report);
    };
    check_exit(&output)?;
    report.available = true;
    report.truncated = output.status.is_none();
    let mut records = output.bytes.split(|byte| *byte == 0);
    records.next_back();
    // Porcelain v1 uses repository-relative paths. Convert them to this workspace's root.
    let prefix = run(command(&path).args(["rev-parse", "--show-prefix"]), 0, 4096)?
        .filter(|output| output.status.is_some_and(|status| status.success()))
        .ok_or_else(|| Fault::new("FILE_GIT", "Cannot resolve the Git workspace prefix."))?;
    let prefix = std::str::from_utf8(&prefix.bytes)
        .checked("FILE_GIT", "Git workspace path is not UTF-8.")?
        .strip_suffix('\n')
        .unwrap_or_default();
    for record in records.filter_map(|record| std::str::from_utf8(record).ok()) {
        if let Some(branch) = record.strip_prefix("## ") {
            let branch = branch.strip_prefix("No commits yet on ").unwrap_or(branch);
            report.branch = Some(branch.split("...").next().unwrap_or(branch).into());
        } else if let Some((code, path)) = record.split_at_checked(2)
            && let Some(path) = path
                .strip_prefix(' ')
                .and_then(|path| path.strip_prefix(prefix))
            && io::relative(path, false).is_ok()
        {
            if report.entries.len() == STATUS_ENTRIES {
                report.truncated = true;
                break;
            }
            let flags = code.as_bytes();
            report.entries.push(GitStatusEntry {
                path: path.into(),
                status: code.into(),
                staged: flags[0] != b' ' && code != "??",
                unstaged: flags[1] != b' ',
            });
        }
    }
    Ok(report)
}

pub(super) fn diff(
    dir: &Dir,
    workspace_path: &str,
    path: Option<&str>,
    staged: bool,
    context_lines: Option<u32>,
    cursor: Option<u64>,
) -> Result<GitDiffPage> {
    if let Some(path) = path {
        io::relative(path, false)?;
        if Path::new(path)
            .components()
            .find_map(|part| match part {
                std::path::Component::Normal(name) => name.to_str(),
                _ => None,
            })
            .is_some_and(|name| name.starts_with('-'))
        {
            return Err(Fault::new(
                "INVALID_FILE_PATH",
                "Choose a relative Git path without a leading hyphen.",
            ));
        }
    }
    let empty = GitDiffPage {
        diff: String::new(),
        next_cursor: None,
        truncated: false,
    };
    let Some(workspace) = workspace(workspace_path)? else {
        return Ok(empty);
    };
    let offset = cursor.unwrap_or_default();
    let context = format!("--unified={}", context_lines.unwrap_or(3).min(100));
    let untracked = if let Some(path) = path
        && !staged
        && untracked::contains(&workspace, path)?
    {
        Some(untracked::snapshot(dir, Path::new(path))?)
    } else {
        None
    };
    let mut git = command(
        untracked
            .as_ref()
            .map_or(workspace.as_path(), |dir| dir.path()),
    );
    git.args([
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--no-renames",
        &context,
    ]);
    if untracked.is_some() {
        git.args(["--no-index", "--", "/dev/null", path.unwrap_or(".")]);
    } else {
        if staged {
            git.arg("--cached");
        }
        git.args(["--", path.unwrap_or(".")]);
    }
    let Some(output) = run(&mut git, offset, DIFF_BYTES)? else {
        return Ok(empty);
    };
    // Git --no-index exits 1 to report differences.
    if !(untracked.is_some() && output.status.is_some_and(|status| status.code() == Some(1))) {
        check_exit(&output)?;
    }
    let mut diff = String::new();
    let mut remaining = output.bytes.as_slice();
    while !remaining.is_empty() {
        match std::str::from_utf8(remaining) {
            Ok(text) => {
                let mut end = text.len().min(DIFF_BYTES - diff.len());
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                diff.push_str(&text[..end]);
                remaining = &remaining[end..];
                break;
            }
            Err(error) => {
                let (valid, rest) = remaining.split_at(error.valid_up_to());
                let mut end = valid.len().min(DIFF_BYTES - diff.len());
                let valid = std::str::from_utf8(valid)
                    .checked("FILE_GIT", "Cannot decode Git diff output.")?;
                while !valid.is_char_boundary(end) {
                    end -= 1;
                }
                diff.push_str(&valid[..end]);
                remaining = &remaining[end..];
                if end < valid.len() || DIFF_BYTES - diff.len() < 3 {
                    break;
                }
                if error.error_len().is_none() && output.status.is_none() {
                    break;
                }
                diff.push('\u{fffd}');
                remaining = &rest[error.error_len().unwrap_or(rest.len())..];
            }
        }
    }
    let consumed = (output.bytes.len() - remaining.len()) as u64;
    let truncated = output.status.is_none() || !remaining.is_empty();
    Ok(GitDiffPage {
        diff,
        next_cursor: (truncated && consumed != 0).then(|| offset + consumed),
        truncated,
    })
}

fn check_exit(output: &process::Output) -> Result<()> {
    if output.status.is_some_and(|status| !status.success()) {
        return Err(Fault::new(
            "FILE_GIT",
            "Git could not read changes in this workspace.",
        ));
    }
    Ok(())
}

#[path = "git/worktree.rs"]
mod worktree;
pub(super) use worktree::add_worktree;
#[path = "git/untracked.rs"]
mod untracked;
