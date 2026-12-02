use super::{command, process, run, workspace};
use crate::{Checked, Result};
use remote_codex_protocol::{Fault, GitWorktreeResult};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const WORKTREE_BYTES: usize = 16 * 1024;
const WORKTREE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

pub(crate) fn add_worktree(
    workspace_path: &str,
    parent: &str,
    name: &str,
) -> Result<GitWorktreeResult> {
    let Some(workspace) = workspace(workspace_path)? else {
        return Err(Fault::new(
            "FILE_GIT_WORKTREE",
            "Choose a Git workspace before creating a worktree.",
        ));
    };
    let destination = worktree_destination(parent, name)?;
    let top_level = repository_root(&workspace)?;
    if destination.starts_with(&top_level) {
        return Err(Fault::new(
            "INVALID_WORKTREE_DESTINATION",
            "Choose a destination outside the existing worktree.",
        ));
    }

    // Pin the resolved commit so a concurrent change to the source HEAD cannot
    // make the reported commit differ from the one Git checks out.
    let head_commit = rev_parse(
        &workspace,
        &["--verify", "HEAD^{commit}"],
        "Cannot resolve the source Git commit.",
    )?;
    let hooks_path = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let mut command = command(&workspace);
    command
        .arg("-c")
        .arg(format!("core.hooksPath={hooks_path}"))
        .args(["worktree", "add", "--detach"])
        .arg(&destination)
        .arg(&head_commit);
    let output = process::capture(
        &mut command,
        0,
        WORKTREE_BYTES,
        Instant::now() + WORKTREE_TIMEOUT,
    )
    .checked("FILE_GIT_WORKTREE", "Cannot create a Git worktree.")?;
    let Some(output) = output else {
        return Err(Fault::new("FILE_GIT_WORKTREE", "Git is not installed."));
    };
    if output.status.is_none() {
        return Err(Fault::unknown(&format!(
            "Git worktree creation may be incomplete at {}. Inspect that directory before retrying.",
            destination.display()
        )));
    }
    if !output.status.is_some_and(|status| status.success()) {
        if std::fs::symlink_metadata(&destination).is_ok() {
            return Err(Fault::unknown(&format!(
                "Git did not confirm worktree creation at {}. Inspect that directory before retrying.",
                destination.display()
            )));
        }
        return Err(Fault::new(
            "FILE_GIT_WORKTREE",
            "Git could not create a worktree at the selected destination.",
        ));
    }
    let path = std::fs::canonicalize(&destination).map_err(|_| {
        Fault::unknown(
            "Git created a worktree, but its destination could not be resolved. Inspect the selected directory.",
        )
    })?;
    Ok(GitWorktreeResult {
        path: path
            .into_os_string()
            .into_string()
            .map_err(|_| Fault::unknown("Git created a worktree at a non-UTF-8 path."))?,
        source_path: workspace.to_str().map(str::to_owned),
        head_commit: Some(head_commit),
    })
}

fn worktree_destination(parent: &str, name: &str) -> Result<PathBuf> {
    if !Path::new(parent).is_absolute() || parent.chars().any(char::is_control) {
        return Err(Fault::new(
            "INVALID_WORKTREE_DESTINATION",
            "Choose an existing absolute remote directory.",
        ));
    }
    if name.trim().is_empty()
        || matches!(name, "." | "..")
        || name.contains(['/', '\\'])
        || name.chars().any(char::is_control)
    {
        return Err(Fault::new(
            "INVALID_WORKTREE_NAME",
            "Enter a new folder name without slashes or control characters.",
        ));
    }
    let parent = std::fs::canonicalize(parent).checked(
        "INVALID_WORKTREE_DESTINATION",
        "The selected remote parent directory is unavailable.",
    )?;
    if !parent.is_dir() {
        return Err(Fault::new(
            "INVALID_WORKTREE_DESTINATION",
            "Choose an existing remote directory.",
        ));
    }
    let destination = parent.join(name);
    match std::fs::symlink_metadata(&destination) {
        Ok(_) => Err(Fault::new(
            "WORKTREE_DESTINATION_EXISTS",
            "Choose a new, empty destination name; existing files are never overwritten.",
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(destination),
        Err(_) => Err(Fault::new(
            "INVALID_WORKTREE_DESTINATION",
            "Cannot inspect the selected destination.",
        )),
    }
}

fn repository_root(workspace: &Path) -> Result<PathBuf> {
    let message = "Cannot resolve the Git repository root.";
    let path = rev_parse(workspace, &["--show-toplevel"], message)?;
    std::fs::canonicalize(path).checked("FILE_GIT_WORKTREE", message)
}

fn rev_parse(workspace: &Path, args: &[&str], message: &str) -> Result<String> {
    let output = run(command(workspace).arg("rev-parse").args(args), 0, 4096)?
        .filter(|output| output.status.is_some_and(|status| status.success()))
        .ok_or_else(|| Fault::new("FILE_GIT_WORKTREE", message))?;
    let text = std::str::from_utf8(&output.bytes).checked("FILE_GIT_WORKTREE", message)?;
    Ok(text.strip_suffix('\n').unwrap_or(text).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

    #[test]
    fn destination_requires_an_existing_parent_and_a_new_leaf() -> TestResult {
        let root = tempfile::tempdir()?;
        let parent = root.path().join("selected");
        std::fs::create_dir(&parent)?;
        let parent_text = parent.to_str().ok_or("invalid temporary path")?;

        let destination = worktree_destination(parent_text, "feature-1")?;
        assert_eq!(destination, parent.canonicalize()?.join("feature-1"));
        std::fs::create_dir(parent.join("already-exists"))?;
        assert_eq!(
            worktree_destination(parent_text, "already-exists")
                .err()
                .map(|fault| fault.code),
            Some("WORKTREE_DESTINATION_EXISTS".into())
        );

        for (parent, name) in [
            ("relative", "worktree"),
            ("/missing/raw-worktree-parent", "worktree"),
            (parent_text, ""),
            (parent_text, ".."),
            (parent_text, "nested/worktree"),
            (parent_text, "nested\\worktree"),
            (parent_text, "bad\nname"),
        ] {
            assert!(
                worktree_destination(parent, name).is_err(),
                "{parent:?}/{name:?}"
            );
        }
        Ok(())
    }

    fn git_output(root: &Path, args: &[&str]) -> TestResult<String> {
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()?;
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?)
    }

    fn git(root: &Path, args: &[&str]) -> TestResult {
        git_output(root, args).map(|_| ())
    }

    #[test]
    fn adds_a_detached_worktree_without_running_repository_hooks() -> TestResult {
        let root = tempfile::tempdir()?;
        let repository = root.path().join("repository");
        std::fs::create_dir(&repository)?;
        git(&repository, &["init", "--quiet", "--initial-branch=main"])?;
        git(&repository, &["config", "user.name", "RAW Test"])?;
        git(
            &repository,
            &["config", "user.email", "raw-test@example.invalid"],
        )?;
        std::fs::write(repository.join("tracked.txt"), "fixture\n")?;
        git(&repository, &["add", "tracked.txt"])?;
        git(&repository, &["commit", "--quiet", "-m", "fixture"])?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let hooks = repository.join(".git/hooks");
            std::fs::create_dir_all(&hooks)?;
            let hook = hooks.join("post-checkout");
            std::fs::write(&hook, "#!/bin/sh\nprintf invoked > \"$PWD/hook-invoked\"\n")?;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))?;
        }

        let expected_head = git_output(&repository, &["rev-parse", "HEAD"])?;
        let source_branch = git_output(&repository, &["branch", "--show-current"])?;
        let source_status = git_output(&repository, &["status", "--porcelain=v1"])?;
        assert_eq!(source_status, "");

        let parent = root.path().join("selected-parent");
        std::fs::create_dir(&parent)?;
        let result = add_worktree(
            repository.to_str().ok_or("invalid repository path")?,
            parent.to_str().ok_or("invalid selected parent")?,
            "review-copy",
        )?;
        let destination = parent.join("review-copy").canonicalize()?;
        assert_eq!(Path::new(&result.path), destination);
        assert_eq!(
            result.source_path.as_deref(),
            repository.canonicalize()?.to_str()
        );
        assert_eq!(
            result.head_commit.as_deref(),
            Some(expected_head.trim_end())
        );
        assert_eq!(git_output(&destination, &["branch", "--show-current"])?, "");
        assert_eq!(
            git_output(&destination, &["rev-parse", "HEAD"])?,
            expected_head
        );
        assert_eq!(
            git_output(&repository, &["branch", "--show-current"])?,
            source_branch
        );
        assert_eq!(
            git_output(&repository, &["status", "--porcelain=v1"])?,
            source_status
        );

        let duplicate = add_worktree(
            repository.to_str().ok_or("invalid repository path")?,
            parent.to_str().ok_or("invalid selected parent")?,
            "review-copy",
        );
        assert_eq!(
            duplicate.err().map(|fault| fault.code),
            Some("WORKTREE_DESTINATION_EXISTS".into())
        );
        assert_eq!(
            git_output(&repository, &["branch", "--show-current"])?,
            source_branch
        );
        assert_eq!(
            git_output(&repository, &["status", "--porcelain=v1"])?,
            source_status
        );
        #[cfg(unix)]
        assert!(!destination.join("hook-invoked").exists());
        Ok(())
    }
}
