use super::diff::unified_diff;
use super::*;
use std::fs;
use std::os::unix::fs::symlink;
use tempfile::tempdir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn snapshot(root: &Path) -> TestResult<Snapshot> {
    Snapshot::capture(&fs::canonicalize(root)?)
        .ok_or_else(|| "small fixture snapshot unavailable".into())
}

#[test]
fn captures_add_update_delete_and_atomic_replacement_with_full_paths() -> TestResult {
    let temp = tempdir()?;
    let root = temp.path().join("workspace");
    fs::create_dir(&root)?;
    fs::write(root.join("updated.txt"), "before\nstays\n")?;
    fs::write(root.join("removed.txt"), "remove me\n")?;
    fs::write(root.join("replaced.txt"), "old identity\n")?;
    let before = snapshot(&root)?;

    fs::write(root.join("created.txt"), "new file\n")?;
    fs::write(root.join("updated.txt"), "after\nstays\n")?;
    fs::remove_file(root.join("removed.txt"))?;
    fs::write(root.join("replacement.tmp"), "new identity\n")?;
    fs::rename(root.join("replacement.tmp"), root.join("replaced.txt"))?;
    let after = before.recapture().ok_or("after snapshot unavailable")?;
    let changes = before.changes(&after);

    assert_eq!(changes.len(), 4);
    let paths: Vec<_> = changes.iter().map(|change| change.path.as_str()).collect();
    let root = fs::canonicalize(&root)?;
    assert_eq!(
        paths,
        vec![
            root.join("created.txt")
                .to_str()
                .ok_or("invalid fixture path")?,
            root.join("removed.txt")
                .to_str()
                .ok_or("invalid fixture path")?,
            root.join("replaced.txt")
                .to_str()
                .ok_or("invalid fixture path")?,
            root.join("updated.txt")
                .to_str()
                .ok_or("invalid fixture path")?,
        ]
    );
    assert!(changes[0].diff.contains("+new file\n"));
    assert!(changes[1].diff.contains("-remove me\n"));
    assert!(
        changes[0]
            .diff
            .starts_with("--- /dev/null\n+++ b/created.txt\n")
    );
    assert!(
        changes[1]
            .diff
            .starts_with("--- a/removed.txt\n+++ /dev/null\n")
    );
    assert!(changes[2].diff.contains("-old identity\n+new identity\n"));
    assert!(changes[3].diff.contains("-before\n+after\n"));
    assert!(!changes[3].diff.contains("-stays\n"));
    Ok(())
}

#[test]
fn recapture_reads_same_size_same_mtime_edits_in_nested_directories() -> TestResult {
    let temp = tempdir()?;
    let root = temp.path().join("workspace");
    let nested = root.join("scripts/project/src");
    fs::create_dir_all(&nested)?;
    let script = nested.join("edited.txt");
    fs::write(&script, "before\n")?;
    fs::write(nested.join("unchanged.txt"), "unchanged\n")?;
    fs::write(nested.join("redacted.txt"), "originally public text\n")?;
    fs::write(root.join("unchanged.txt"), "also unchanged\n")?;
    let before = snapshot(&root)?;
    let modified = fs::metadata(&script)?.modified()?;

    fs::write(&script, "after!\n")?;
    fs::write(
        nested.join("redacted.txt"),
        "token = \"test-only-fixture-token-12345\"\n",
    )?;
    fs::File::options()
        .write(true)
        .open(&script)?
        .set_times(fs::FileTimes::new().set_modified(modified))?;
    assert_eq!(fs::metadata(&script)?.modified()?, modified);
    let after = before.recapture().ok_or("after snapshot unavailable")?;
    let unchanged = Path::new("scripts/project/src/unchanged.txt");
    assert!(
        before
            .files
            .get(unchanged)
            .zip(after.files.get(unchanged))
            .is_some_and(|(old, new)| Arc::ptr_eq(old, new))
    );
    let changes = before.changes(&after);

    assert_eq!(changes.len(), 1);
    assert!(changes[0].path.ends_with("/scripts/project/src/edited.txt"));
    assert!(changes[0].diff.contains("-before\n+after!\n"));
    Ok(())
}

#[test]
fn preserves_no_newline_and_empty_file_additions() -> TestResult {
    let temp = tempdir()?;
    let root = temp.path().join("workspace");
    fs::create_dir(&root)?;
    fs::write(root.join("eof.txt"), "before")?;
    let before = snapshot(&root)?;
    fs::write(root.join("eof.txt"), "after")?;
    fs::write(root.join("empty.txt"), "")?;
    let after = snapshot(&root)?;
    let changes = before.changes(&after);
    assert_eq!(changes.len(), 2);
    let eof = changes
        .iter()
        .find(|change| change.path.ends_with("eof.txt"))
        .ok_or("missing file diff")?;
    assert!(
        eof.diff.contains(
            "-before\n\\ No newline at end of file\n+after\n\\ No newline at end of file\n"
        )
    );
    let empty = changes
        .iter()
        .find(|change| change.path.ends_with("empty.txt"))
        .ok_or("missing file diff")?;
    assert_eq!(empty.diff, "--- /dev/null\n+++ b/empty.txt\n");
    Ok(())
}

#[test]
fn ignores_dependencies_credentials_binary_and_symlinks() -> TestResult {
    let temp = tempdir()?;
    let root = temp.path().join("workspace");
    let outside = temp.path().join("outside.txt");
    fs::create_dir_all(root.join("node_modules/pkg"))?;
    fs::create_dir_all(root.join(".ssh"))?;
    fs::write(
        root.join("node_modules/pkg/index.js"),
        "before dependency\n",
    )?;
    fs::write(root.join(".ssh/id_ed25519"), "test-only-private-key\n")?;
    fs::write(root.join("notes.txt"), "before\n")?;
    fs::write(&outside, "outside secret\n")?;
    symlink(&outside, root.join("outside-link.txt"))?;
    fs::write(root.join("binary.dat"), [0, 1, 2, 3])?;
    let before = snapshot(&root)?;

    fs::write(root.join("node_modules/pkg/index.js"), "after dependency\n")?;
    fs::write(root.join(".ssh/id_ed25519"), "changed private key\n")?;
    fs::remove_file(root.join("outside-link.txt"))?;
    fs::write(root.join("outside-link.txt"), "now regular\n")?;
    fs::write(root.join("binary.dat"), [0, 5, 6])?;
    fs::write(root.join("notes.txt"), "after\n")?;
    let after = snapshot(&root)?;
    let changes = before.changes(&after);
    assert_eq!(changes.len(), 1);
    assert!(changes[0].path.ends_with("notes.txt"));
    assert!(!changes[0].diff.contains("private key"));
    assert!(!changes[0].diff.contains("dependency"));
    assert_eq!(fs::read_to_string(&outside)?, "outside secret\n");
    Ok(())
}

#[test]
fn a_replaced_workspace_root_does_not_produce_additions_or_deletions() -> TestResult {
    let temp = tempdir()?;
    let root = temp.path().join("workspace");
    let moved = temp.path().join("moved");
    let replacement = temp.path().join("replacement");
    fs::create_dir(&root)?;
    fs::write(root.join("before.txt"), "before\n")?;
    fs::create_dir(&replacement)?;
    fs::write(replacement.join("after.txt"), "after\n")?;
    let before = snapshot(&root)?;
    fs::rename(&root, &moved)?;
    fs::rename(&replacement, &root)?;
    let after = before.recapture().ok_or("after snapshot unavailable")?;
    assert!(before.changes(&after).is_empty());
    Ok(())
}

#[test]
fn excludes_changed_paths_when_they_become_symlinks() -> TestResult {
    let temp = tempdir()?;
    let root = temp.path().join("workspace");
    let outside = temp.path().join("outside.txt");
    fs::create_dir(&root)?;
    fs::write(root.join("file.txt"), "before\n")?;
    fs::write(&outside, "outside\n")?;
    let before = snapshot(&root)?;
    fs::remove_file(root.join("file.txt"))?;
    symlink(&outside, root.join("file.txt"))?;
    let after = snapshot(&root)?;
    assert!(before.changes(&after).is_empty());
    Ok(())
}

#[test]
fn line_diff_keeps_separate_hunks_and_only_marks_changed_lines() -> TestResult {
    let diff = unified_diff(
        "a.txt",
        Some("one\ntwo\nold\nfour\nfive\nsix\nseven\neight\nnine\nten\nold2\ntwelve\n"),
        Some("one\ntwo\nnew\nfour\nfive\nsix\nseven\neight\nnine\nten\nnew2\ntwelve\n"),
    )
    .ok_or("missing unified diff")?;
    assert_eq!(diff.matches("@@ ").count(), 2);
    assert!(diff.contains("-old\n+new\n"));
    assert!(diff.contains("-old2\n+new2\n"));
    assert!(!diff.contains("-five\n"));
    Ok(())
}

#[test]
fn common_prefix_and_suffix_keep_large_files_with_small_edits() -> TestResult {
    let before = (0..1_000)
        .map(|line| format!("line {line}\n"))
        .collect::<String>();
    let after = before.replacen("line 500\n", "edited 500\n", 1);
    let diff =
        unified_diff("large.txt", Some(&before), Some(&after)).ok_or("missing unified diff")?;
    assert!(diff.contains("-line 500\n+edited 500\n"));
    assert!(!diff.contains("-line 499\n"));
    assert!(!diff.contains("-line 501\n"));
    Ok(())
}

#[test]
fn large_rewrites_keep_a_complete_replacement_hunk() -> TestResult {
    let old = "old line\n".repeat(900);
    let new = "new line\n".repeat(900);
    let diff = unified_diff("rewritten.txt", Some(&old), Some(&new)).ok_or("missing rewrite")?;
    assert_eq!(diff.matches("-old line\n").count(), 900);
    assert_eq!(diff.matches("+new line\n").count(), 900);
    assert!(diff.contains("@@ -1,900 +1,900 @@"));
    Ok(())
}

#[test]
fn skips_credential_literals_without_hiding_source_identifiers() -> TestResult {
    let temp = tempdir()?;
    let root = temp.path().join("workspace");
    fs::create_dir(&root)?;
    fs::write(
        root.join("tokenizer.ts"),
        "const token = getTokenFromProvider();\nlet access_token: String = value;\n",
    )?;
    fs::write(
        root.join("settings.txt"),
        "token = \"actual-test-token-1234567890abcdef\"\n",
    )?;
    let before = snapshot(&root)?;
    fs::write(
        root.join("tokenizer.ts"),
        "const token = getTokenFromProvider();\nlet access_token: String = changed;\n",
    )?;
    fs::write(
        root.join("settings.txt"),
        "token = \"other-test-token-1234567890abcdef\"\n",
    )?;
    let after = snapshot(&root)?;
    let changes = before.changes(&after);
    assert_eq!(changes.len(), 1);
    assert!(changes[0].path.ends_with("tokenizer.ts"));
    assert!(changes[0].diff.contains("access_token"));
    assert!(!changes[0].diff.contains("actual-test-token"));
    assert!(!changes[0].diff.contains("other-test-token"));
    Ok(())
}

#[test]
fn rejects_a_noncanonical_workspace_alias() -> TestResult {
    let temp = tempdir()?;
    let root = temp.path().join("workspace");
    let alias = temp.path().join("alias");
    fs::create_dir(&root)?;
    symlink(&root, &alias)?;
    let canonical = fs::canonicalize(&root)?;
    assert!(Snapshot::capture(&canonical).is_some());
    assert!(Snapshot::capture(&alias).is_none());
    Ok(())
}

#[test]
fn capture_stops_when_the_snapshot_byte_budget_would_be_exceeded() -> TestResult {
    let temp = tempdir()?;
    let root = temp.path().join("workspace");
    fs::create_dir(&root)?;
    let payload = vec![b'x'; 512 * 1024];
    for index in 0..17 {
        fs::write(root.join(format!("file-{index}.txt")), &payload)?;
    }
    assert!(Snapshot::capture(&fs::canonicalize(&root)?).is_none());
    Ok(())
}
