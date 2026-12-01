use super::*;

#[test]
fn git_diff_uses_an_empty_baseline_for_untracked_files() -> TestResult {
    use std::{os::unix::fs::symlink, process::Command};

    let root = tempfile::tempdir()?;
    let repository = root.path().join("nested");
    std::fs::create_dir(&repository)?;
    let git = |args: &[&str]| -> TestResult {
        let output = Command::new("git")
            .current_dir(&repository)
            .args(args)
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    };
    git(&["init", "-q", "-b", "topic"])?;
    std::fs::write(repository.join("both.txt"), "baseline\n")?;
    std::fs::write(repository.join("unstaged.txt"), "seed\n")?;
    git(&["add", "both.txt", "unstaged.txt"])?;
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "-c",
        "commit.gpgSign=false",
        "commit",
        "-qm",
        "baseline",
    ])?;
    std::fs::write(repository.join("both.txt"), "index\n")?;
    git(&["add", "both.txt"])?;
    std::fs::write(repository.join("both.txt"), "working\n")?;
    std::fs::write(repository.join("unstaged.txt"), "modified\n")?;
    std::fs::write(repository.join(".gitignore"), "ignored.txt\n")?;
    std::fs::write(repository.join("ignored.txt"), "ignored\n")?;
    std::fs::write(repository.join("untracked.txt"), "new contents\n")?;
    std::fs::write(repository.join("large.txt"), "é".repeat(70_000))?;
    std::fs::File::create(repository.join("oversized.txt"))?
        .set_len(remote_codex_protocol::MAX_TEXT_FILE as u64 + 1)?;
    std::fs::write(repository.join("binary.dat"), b"\0\x01")?;
    std::fs::write(root.path().join("outside.txt"), "do not open\n")?;
    symlink("../outside.txt", repository.join("linked.txt"))?;
    symlink("..", repository.join("linked-parent"))?;

    let parent = root.path().to_str().ok_or("invalid parent path")?;
    let repository = repository.to_str().ok_or("invalid repository path")?;
    let mut files = Files::default();
    let mut run = |root: &str, operation| files.dispatch("test", root, None, &operation);
    let diff = |path: &str, staged, cursor| FileRequest::GitDiff {
        path: Some(path.into()),
        staged,
        context_lines: None,
        cursor,
    };
    assert_eq!(run(parent, FileRequest::GitStatus)?["available"], false);
    let status = run(repository, FileRequest::GitStatus)?;
    assert_eq!(status["branch"], "topic");
    let entries = status["entries"]
        .as_array()
        .ok_or("missing Git status entries")?;
    for (path, status) in [
        ("both.txt", "MM"),
        ("unstaged.txt", " M"),
        ("untracked.txt", "??"),
    ] {
        assert!(
            entries
                .iter()
                .any(|entry| entry["path"] == path && entry["status"] == status)
        );
    }
    for (path, staged, expected) in [
        ("both.txt", true, "-baseline\n+index\n"),
        ("both.txt", false, "-index\n+working\n"),
        (
            "untracked.txt",
            false,
            "--- /dev/null\n+++ b/untracked.txt\n@@ -0,0 +1 @@\n+new contents\n",
        ),
        (
            "binary.dat",
            false,
            "Binary files /dev/null and b/binary.dat differ",
        ),
        ("linked.txt", false, "+../outside.txt\n"),
    ] {
        let page = run(repository, diff(path, staged, None))?;
        let patch = page["diff"].as_str().ok_or("missing Git diff")?;
        assert!(patch.contains(expected), "{path}: {patch}");
        assert!(!patch.contains("do not open"));
    }
    assert_eq!(
        run(repository, diff("untracked.txt", true, None))?["diff"],
        ""
    );
    assert_eq!(
        run(repository, diff("ignored.txt", false, None))?["diff"],
        ""
    );
    let linked_parent = run(repository, diff("linked-parent/outside.txt", false, None));
    assert!(linked_parent.is_err() || linked_parent?["diff"] == "");
    let oversized = run(repository, diff("oversized.txt", false, None));
    assert!(matches!(oversized, Err(fault) if fault.code == "FILE_TOO_LARGE"));
    let first = run(repository, diff("large.txt", false, None))?;
    let cursor = first["next_cursor"].as_u64().ok_or("missing next cursor")?;
    let second = run(repository, diff("large.txt", false, Some(cursor)))?;
    assert_eq!(second["truncated"], false);
    assert_eq!(
        [first, second]
            .iter()
            .filter_map(|page| page["diff"].as_str())
            .map(|patch| patch.matches('é').count())
            .sum::<usize>(),
        70_000
    );
    Ok(())
}
