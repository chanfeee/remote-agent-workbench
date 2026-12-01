use super::*;

#[test]
fn search_times_out_explicitly_when_resuming_without_progress() -> TestResult {
    use super::super::search_paths::Candidates;
    use std::time::Duration;

    let root = tempfile::tempdir()?;
    std::fs::write(root.path().join("file.txt"), "needle needle needle")?;
    let dir = Dir::open_ambient_dir(root.path(), cap_std::ambient_authority())?;
    let search = |cursor, deadline| {
        search::Search::build(
            &dir,
            Some(Candidates {
                paths: vec!["file.txt".into()],
                truncated: false,
            }),
            None,
            Some(1),
            cursor,
            deadline,
        )
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    let first = search(None, deadline)?.text("needle", true)?;
    let cursor = first
        .next_cursor
        .as_deref()
        .ok_or("missing text continuation")?;
    assert!(
        search(Some(cursor), Instant::now())?
            .text("needle", true)
            .is_err_and(|error| error.code == "FILE_SEARCH_TIMEOUT")
    );
    let second = search(Some(cursor), deadline)?.text("needle", true)?;
    let third = search(second.next_cursor.as_deref(), deadline)?.text("needle", true)?;
    assert_eq!(second.matches[0].column, 8);
    assert_eq!(third.matches[0].column, 15);
    assert!(third.next_cursor.is_none());

    let find_cursor = r#"{"path":"file.txt","line":0,"column":0}"#;
    assert!(
        search(Some(find_cursor), Instant::now())?
            .find("")
            .is_err_and(|error| error.code == "FILE_SEARCH_TIMEOUT")
    );
    Ok(())
}

#[test]
fn search_skips_unreadable_files_directories_and_ignore_rules() -> TestResult {
    use std::{fs, os::unix::fs::PermissionsExt, time::Duration};

    let root = tempfile::tempdir()?;
    let path = root.path();
    fs::create_dir(path.join("blocked"))?;
    fs::write(path.join("blocked/nested.txt"), "needle")?;
    fs::write(path.join("blocked.txt"), "needle")?;
    fs::write(path.join("readable.txt"), "needle")?;
    fs::write(path.join(".gitignore"), "readable.txt\n")?;
    let dir = Dir::open_ambient_dir(path, cap_std::ambient_authority())?;
    let workspace = path.to_str().ok_or("invalid workspace path")?;
    let restricted = ["blocked.txt", "blocked", ".gitignore"];
    let pages = (|| -> std::result::Result<_, Box<dyn std::error::Error>> {
        for name in restricted {
            fs::set_permissions(path.join(name), fs::Permissions::from_mode(0o000))?;
        }
        let mut pages = Vec::new();
        for query in [
            search::Search::build(
                &dir,
                None,
                Some("*.txt"),
                None,
                None,
                Instant::now() + Duration::from_secs(2),
            )?,
            search::Search::new(&dir, workspace, Some("*.txt"), None, None)?,
        ] {
            pages.push((query.find("")?, query.text("needle", true)?));
        }
        Ok(pages)
    })();
    for name in restricted {
        fs::set_permissions(path.join(name), fs::Permissions::from_mode(0o700))?;
    }
    for (find, text) in pages? {
        if !nix::unistd::geteuid().is_root() {
            assert_eq!(find.paths, ["readable.txt"]);
            assert_eq!(text.matches.len(), 1);
            assert_eq!(text.matches[0].path, "readable.txt");
        }
        assert!(!find.truncated && !text.truncated);
    }
    Ok(())
}

#[test]
fn rust_search_filters_and_pages_without_ripgrep() -> TestResult {
    use std::time::Duration;
    let root = tempfile::tempdir()?;
    let path = root.path();
    for folder in ["src/nested", "target", "node_modules", ".git", "ignored"] {
        std::fs::create_dir_all(path.join(folder))?;
    }
    std::fs::write(path.join(".gitignore"), "/ignored/\n*.log\n!keep.log\n")?;
    for file in [
        "ignored/a.rs",
        ".git/a.rs",
        "target/a.rs",
        "node_modules/a.rs",
        "src/skip.log",
    ] {
        std::fs::write(path.join(file), "needle")?;
    }
    std::fs::write(path.join("src/.gitignore"), "/nested/drop.rs\n")?;
    std::fs::write(path.join("src/nested/drop.rs"), "needle")?;
    std::fs::write(path.join("src/a.rs"), "é NEEDLE needle\n")?;
    std::fs::write(path.join("src/nested/b.rs"), "needle")?;
    std::fs::write(path.join("keep.log"), "needle")?;
    std::fs::write(path.join("src/binary.rs"), b"needle\0")?;
    let mut large = vec![b'x'; 2 * 1024 * 1024 + 1];
    large[..6].copy_from_slice(b"needle");
    std::fs::write(path.join("src/large.rs"), large)?;
    std::os::unix::fs::symlink(path.join("keep.log"), path.join("src/link.rs"))?;
    let dir = Dir::open_ambient_dir(path, cap_std::ambient_authority())?;
    let search = |glob, limit, cursor| {
        search::Search::build(
            &dir,
            None,
            glob,
            Some(limit),
            cursor,
            Instant::now() + Duration::from_secs(2),
        )
    };
    let page = search(Some("**/*.rs"), 1, None)?.find("")?;
    assert_eq!(page.paths, ["src/a.rs"]);
    assert!(page.truncated);
    let page = search(Some("**/*.rs"), 3, page.next_cursor.as_deref())?.find("")?;
    assert_eq!(
        page.paths,
        ["src/binary.rs", "src/large.rs", "src/nested/b.rs"]
    );
    assert!(!page.truncated);
    assert_eq!(
        search(Some("*.log"), 10, None)?.find("")?.paths,
        ["keep.log"]
    );

    let first = search(Some("*.rs"), 1, None)?.text("needle", false)?;
    assert_eq!((first.matches[0].line, first.matches[0].column), (1, 3));
    let next = search(Some("*.rs"), 2, first.next_cursor.as_deref())?.text("needle", false)?;
    assert_eq!((next.matches[0].line, next.matches[0].column), (1, 10));
    assert_eq!(next.matches[1].path, "src/nested/b.rs");
    assert!(!next.truncated);
    assert_eq!(
        search(Some("*.rs"), 10, None)?
            .text("needle", true)?
            .matches
            .len(),
        2
    );
    // Exercise production backend selection with the same ignore fixture.
    let workspace = path.to_str().ok_or("invalid test path")?;
    let page = search::Search::new(&dir, workspace, Some("**/*.rs"), None, None)?.find("")?;
    assert_eq!(
        page.paths,
        [
            "src/a.rs",
            "src/binary.rs",
            "src/large.rs",
            "src/nested/b.rs"
        ]
    );
    Ok(())
}

#[test]
fn recursive_remove_rejects_root_and_symlinks_before_mutation() -> TestResult {
    let root = tempfile::tempdir()?;
    let outside = tempfile::tempdir()?;
    let path = root.path();
    let workspace = path.to_str().ok_or("invalid test path")?;
    std::fs::create_dir(path.join("tree"))?;
    std::fs::write(path.join("tree/file"), "inside")?;
    std::fs::write(outside.path().join("secret"), "outside")?;
    std::os::unix::fs::symlink(outside.path(), path.join("tree/link"))?;
    let mut files = Files::default();
    for invalid in [".", "tree/link", "tree/link/secret", "tree"] {
        let error = files
            .dispatch(
                "owner",
                workspace,
                None,
                &F::RemoveTree {
                    path: invalid.into(),
                    expected_revision: None,
                },
            )
            .err()
            .ok_or("expected recursive removal to fail")?;
        assert!(!matches!(invalid, "tree/link" | "tree") || error.code == "FILE_REMOVE_SYMLINK");
    }
    assert_eq!(std::fs::read_dir(path)?.count(), 1);
    assert_eq!(std::fs::read_to_string(path.join("tree/file"))?, "inside");
    assert_eq!(
        std::fs::read_to_string(outside.path().join("secret"))?,
        "outside"
    );
    assert!(
        files
            .dispatch(
                "owner",
                workspace,
                None,
                &F::RemoveTree {
                    path: "tree/file".into(),
                    expected_revision: Some("stale".into())
                }
            )
            .is_err_and(|error| error.code == "FILE_CONFLICT")
    );
    std::fs::remove_file(path.join("tree/link"))?;
    assert!(
        files
            .dispatch(
                "owner",
                workspace,
                None,
                &F::Remove {
                    path: "tree".into()
                }
            )
            .is_err()
    );
    let result = files.dispatch(
        "owner",
        workspace,
        None,
        &F::RemoveTree {
            path: "tree".into(),
            expected_revision: None,
        },
    )?;
    assert_eq!(result["removed"], 2);
    assert_eq!(std::fs::read_dir(path)?.count(), 0);
    Ok(())
}

#[test]
fn git_status_and_diff_are_scoped_and_paged() -> TestResult {
    use std::process::Command;
    let root = tempfile::tempdir()?;
    let directory = root.path();
    let root_path = directory.to_str().ok_or("invalid repository path")?;
    assert!(!git::status(root_path)?.available);

    match Command::new("git")
        .current_dir(directory)
        .args(["init", "-q"])
        .output()
    {
        Ok(output) => assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    let workspace = directory.join("project");
    std::fs::create_dir(&workspace)?;
    let path = workspace.join("[a].txt");
    std::fs::write(&path, "index\n")?;
    let output = Command::new("git")
        .current_dir(directory)
        .args(["add", "--", "project"])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::write(directory.join("outside.txt"), "outside\n")?;
    std::fs::write(&path, "é".repeat(70_000))?;

    let workspace = workspace.to_str().ok_or("invalid workspace path")?;
    let dir = Dir::open_ambient_dir(workspace, cap_std::ambient_authority())?;
    let report = git::status(workspace)?;
    assert!(report.available);
    assert!(report.branch.is_some());
    assert_eq!(report.entries.len(), 1);
    assert_eq!(report.entries[0].path, "[a].txt");
    assert!(report.entries[0].staged && report.entries[0].unstaged);
    assert!(git::diff(&dir, workspace, Some("../outside.txt"), false, None, None).is_err());
    assert!(git::diff(&dir, workspace, Some("-"), false, None, None).is_err());

    let staged = git::diff(&dir, workspace, Some("[a].txt"), true, None, None)?;
    assert!(staged.diff.contains("+index\n"));
    let first = git::diff(&dir, workspace, Some("[a].txt"), false, None, None)?;
    assert!(first.truncated);
    assert!(first.diff.len() <= 128 * 1024);
    let second = git::diff(
        &dir,
        workspace,
        Some("[a].txt"),
        false,
        None,
        first.next_cursor,
    )?;
    assert!(!second.truncated);
    assert_eq!(
        format!("{}{}", first.diff, second.diff)
            .matches('é')
            .count(),
        70_000
    );
    Ok(())
}

#[test]
fn large_utf8_log_tail_pages_back_without_splitting_characters() -> TestResult {
    use remote_codex_protocol::FileTailChunk;
    let root = tempfile::tempdir()?;
    let workspace = root.path().to_str().ok_or("invalid path")?;
    let name = "run.log";
    let text = "🧪\n".repeat(900_000);
    std::fs::write(root.path().join(name), &text)?;
    let mut files = Files::default();
    let mut read =
        |end_offset, max_bytes| -> std::result::Result<FileTailChunk, Box<dyn std::error::Error>> {
            Ok(serde_json::from_value(files.dispatch(
                "owner",
                workspace,
                None,
                &F::ReadTail {
                    path: name.into(),
                    max_bytes,
                    end_offset,
                },
            )?)?)
        };
    let tail = read(None, u64::MAX)?;
    assert!(tail.truncated_head);
    assert_eq!(tail.end_offset, text.len() as u64);
    assert_eq!(tail.total_bytes, tail.end_offset);
    assert_eq!(tail.text, text[tail.start_offset as usize..]);
    assert!(tail.text.len() <= 256 * 1024);
    let earlier = read(Some(tail.start_offset), 256 * 1024)?;
    assert_eq!(earlier.end_offset, tail.start_offset);
    assert_eq!(earlier.revision, tail.revision);
    assert_eq!(
        earlier.text,
        text[earlier.start_offset as usize..earlier.end_offset as usize]
    );
    let inside_scalar = read(Some(7), 64)?;
    assert_eq!(inside_scalar.text, "🧪\n");
    assert_eq!(inside_scalar.end_offset, 5);
    Ok(())
}

#[test]
fn tail_rejects_binary_and_malformed_utf8() -> TestResult {
    let root = tempfile::tempdir()?;
    let workspace = root.path().to_str().ok_or("invalid path")?;
    let mut files = Files::default();
    let mut binary_with_text_tail = vec![b'x'; 5 * 1024 * 1024];
    binary_with_text_tail[0] = 0;
    for bytes in [
        b"text\0".as_slice(),
        b"text\xff",
        b"text\xf0\x9f",
        &binary_with_text_tail,
    ] {
        std::fs::write(root.path().join("binary"), bytes)?;
        let error = files
            .dispatch(
                "owner",
                workspace,
                None,
                &F::ReadTail {
                    path: "binary".into(),
                    max_bytes: 256 * 1024,
                    end_offset: None,
                },
            )
            .err()
            .ok_or("expected a binary error")?;
        assert_eq!(error.code, "FILE_BINARY");
    }
    Ok(())
}

#[test]
fn staged_writes_keep_binary_attachments_out_of_the_text_write_contract() -> TestResult {
    let root = tempfile::tempdir()?;
    let workspace = root.path().to_str().ok_or("invalid path")?;
    std::fs::create_dir_all(root.path().join(".remote-codex/attachments"))?;
    let mut files = Files::default();
    let png = b"\x89PNG\r\n\x1a\n";
    for path in ["figure.png", ".remote-codex/attachments/figure.png"] {
        let stage = files.dispatch(
            "owner",
            workspace,
            None,
            &F::BeginWrite {
                path: path.into(),
                revision: None,
                length: png.len() as u64,
            },
        )?;
        let token = stage["token"].as_str().ok_or("missing token")?.to_owned();
        files.dispatch(
            "owner",
            workspace,
            None,
            &F::WriteChunk {
                token: token.clone(),
                offset: 0,
                bytes: png.into(),
            },
        )?;
        let commit = files.dispatch("owner", workspace, None, &F::CommitWrite { token });
        if path == "figure.png" {
            assert_eq!(
                commit.err().ok_or("expected a text encoding error")?.code,
                "FILE_ENCODING"
            );
        } else {
            commit?;
            assert_eq!(std::fs::read(root.path().join(path))?, png);
        }
    }
    Ok(())
}
