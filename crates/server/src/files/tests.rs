use super::*;
use remote_codex_protocol::{FILE_CHUNK, FileChunk, FileRequest as F};
use sha2::{Digest, Sha256};
type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

#[tokio::test]
async fn file_requests_reject_a_replaced_workspace_root() -> TestResult {
    let root = tempfile::tempdir()?;
    let original = root.path().join("workspace");
    let moved = root.path().join("moved");
    let replacement = root.path().join("replacement");
    std::fs::create_dir(&original)?;
    std::fs::create_dir(&replacement)?;
    let (workspace, identity) =
        crate::config::workspace_identity(original.to_str().ok_or("invalid test path")?).await?;
    let mut files = Files::default();
    let list = F::List { path: ".".into() };
    files.dispatch("owner", &workspace, Some(&identity), &list)?;
    let staged = files.dispatch(
        "owner",
        &workspace,
        Some(&identity),
        &F::BeginWrite {
            path: "note.txt".into(),
            revision: None,
            length: 5,
        },
    )?;
    let token = staged["token"].as_str().ok_or("missing token")?.to_owned();
    files.dispatch(
        "owner",
        &workspace,
        Some(&identity),
        &F::WriteChunk {
            token: token.clone(),
            offset: 0,
            bytes: b"draft".into(),
        },
    )?;

    std::fs::rename(&original, &moved)?;
    std::os::unix::fs::symlink(&replacement, &original)?;
    for operation in [
        F::CommitWrite {
            token: token.clone(),
        },
        F::GitStatus,
    ] {
        assert!(
            files
                .dispatch("owner", &workspace, Some(&identity), &operation)
                .is_err_and(|error| error.code == "FILE_ROOT_CHANGED")
        );
    }
    assert_eq!(std::fs::read_dir(&moved)?.count(), 1);
    let cancel = F::CancelWrite { token };
    assert!(
        files
            .dispatch("other", &workspace, Some(&identity), &cancel)
            .is_err_and(|error| error.code == "FILE_UPLOAD_EXPIRED")
    );
    files.dispatch("owner", &workspace, Some(&identity), &cancel)?;
    assert_eq!(std::fs::read_dir(&moved)?.count(), 0);
    assert_eq!(std::fs::read_dir(&replacement)?.count(), 0);
    std::fs::remove_file(&original)?;
    std::fs::create_dir(&original)?;
    let create = F::CreateDirectory {
        path: "entry".into(),
    };
    assert!(
        files
            .dispatch("owner", &workspace, Some(&identity), &create)
            .is_err_and(|error| error.code == "FILE_ROOT_CHANGED")
    );
    assert!(!original.join("entry").exists());
    files.dispatch("owner", &workspace, None, &list)?;
    Ok(())
}

#[test]
fn staged_writes_preserve_conflicts_and_enforce_upload_ownership() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().to_str().ok_or("invalid test path")?;
    std::fs::write(root.path().join("file.txt"), "before")?;
    let mut files = Files::default();
    let read = files.dispatch(
        "owner",
        path,
        None,
        &F::Read {
            path: "file.txt".into(),
            offset: 0,
            revision: None,
        },
    )?;
    let revision = read["revision"]
        .as_str()
        .ok_or("missing revision")?
        .to_owned();
    let stage = files.dispatch(
        "owner",
        path,
        None,
        &F::BeginWrite {
            path: "file.txt".into(),
            revision: Some(revision),
            length: 5,
        },
    )?;
    let token = stage["token"].as_str().ok_or("missing token")?.to_owned();
    let write = F::WriteChunk {
        token: token.clone(),
        offset: 0,
        bytes: b"after".into(),
    };
    assert!(files.dispatch("other", path, None, &write).is_err());
    files.dispatch("owner", path, None, &write)?;
    std::fs::write(root.path().join("file.txt"), "external edit")?;
    assert_eq!(
        files
            .dispatch("owner", path, None, &F::CommitWrite { token })
            .err()
            .ok_or("expected conflict")?
            .code,
        "FILE_CONFLICT"
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("file.txt"))?,
        "external edit"
    );
    assert_eq!(std::fs::read_dir(root.path())?.count(), 1);
    Ok(())
}

#[test]
fn staged_write_rejects_a_moved_or_replaced_parent() -> TestResult {
    let root = tempfile::tempdir()?;
    let workspace = root.path().to_str().ok_or("invalid test path")?;
    let mut files = Files::default();
    std::fs::create_dir(root.path().join("sub"))?;
    let stage = files.dispatch(
        "owner",
        workspace,
        None,
        &F::BeginWrite {
            path: "sub/file.txt".into(),
            revision: None,
            length: 4,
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
            bytes: b"data".into(),
        },
    )?;
    let moved = root.path().join("moved_sub");
    std::fs::rename(root.path().join("sub"), &moved)?;
    std::fs::create_dir(root.path().join("sub"))?;
    assert!(
        files
            .dispatch("owner", workspace, None, &F::CommitWrite { token })
            .is_err_and(|error| error.code == "FILE_CONFLICT")
    );
    assert_eq!(std::fs::read_dir(&moved)?.count(), 0);
    assert_eq!(std::fs::read_dir(root.path().join("sub"))?.count(), 0);
    Ok(())
}

#[test]
fn chunked_read_and_commit_handle_utf8_and_empty_files() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().to_str().ok_or("invalid path")?;
    let mut files = Files::default();
    for (name, text) in [
        ("unicode.txt", "跨服务器开发\n".repeat(24000)),
        ("empty.txt", String::new()),
    ] {
        let stage = files.dispatch(
            "owner",
            path,
            None,
            &F::BeginWrite {
                path: name.into(),
                revision: None,
                length: text.len() as u64,
            },
        )?;
        let token = stage["token"].as_str().ok_or("missing token")?.to_owned();
        for (index, bytes) in text.as_bytes().chunks(FILE_CHUNK).enumerate() {
            files.dispatch(
                "owner",
                path,
                None,
                &F::WriteChunk {
                    token: token.clone(),
                    offset: (index * FILE_CHUNK) as u64,
                    bytes: bytes.into(),
                },
            )?;
        }
        let result = files.dispatch("owner", path, None, &F::CommitWrite { token })?;
        let revision = result["revision"]
            .as_str()
            .ok_or("missing revision")?
            .to_owned();
        assert_eq!(revision, format!("{:x}", Sha256::digest(text.as_bytes())));
        let dir = Dir::open_ambient_dir(root.path(), cap_std::ambient_authority())?;
        let file = dir.open(name)?;
        assert_eq!(
            files.revisions.get(io::stamp(&file)?),
            Some(revision.as_str())
        );
        let mut bytes = Vec::new();
        loop {
            let chunk: FileChunk = serde_json::from_value(files.dispatch(
                "owner",
                path,
                None,
                &F::Read {
                    path: name.into(),
                    offset: bytes.len() as u64,
                    revision: Some(revision.clone()),
                },
            )?)?;
            bytes.extend(chunk.bytes);
            if bytes.len() as u64 == chunk.length {
                break;
            }
        }
        assert_eq!(String::from_utf8(bytes)?, text);
    }
    Ok(())
}

#[test]
fn chunk_reads_cache_exact_revisions_and_detect_external_edits() -> TestResult {
    let root = tempfile::tempdir()?;
    let workspace = root.path().to_str().ok_or("invalid path")?;
    let path = root.path().join("file");
    let original = [vec![b'a'; FILE_CHUNK], b"tail".to_vec()].concat();
    std::fs::write(&path, &original)?;
    let mut files = Files::default();
    let read = |files: &mut Files, offset, revision| {
        files.dispatch(
            "owner",
            workspace,
            None,
            &F::Read {
                path: "file".into(),
                offset,
                revision,
            },
        )
    };
    let first: FileChunk = serde_json::from_value(read(&mut files, 0, None)?)?;
    assert_eq!(first.bytes, original[..FILE_CHUNK]);
    assert_eq!(first.revision, format!("{:x}", Sha256::digest(&original)));
    let dir = Dir::open_ambient_dir(root.path(), cap_std::ambient_authority())?;
    assert_eq!(
        files.revisions.get(io::stamp(&dir.open("file")?)?),
        Some(first.revision.as_str())
    );
    let offset = (FILE_CHUNK - 2) as u64;
    let tail: FileChunk =
        serde_json::from_value(read(&mut files, offset, Some(first.revision.clone()))?)?;
    assert_eq!(tail.bytes, b"aatail");
    assert_eq!(tail.length, original.len() as u64);
    assert_eq!(tail.revision, first.revision);

    let edited = [vec![b'b'; FILE_CHUNK], b"edit".to_vec()].concat();
    std::fs::write(root.path().join("replacement"), &edited)?;
    std::fs::rename(root.path().join("replacement"), path)?;
    assert!(
        read(&mut files, offset, Some(first.revision)).is_err_and(|e| e.code == "FILE_CONFLICT")
    );
    let updated: FileChunk = serde_json::from_value(read(&mut files, offset, None)?)?;
    assert_eq!(updated.bytes, b"bbedit");
    assert_eq!(updated.revision, format!("{:x}", Sha256::digest(&edited)));
    Ok(())
}

#[test]
fn file_capability_rejects_traversal_and_external_symlinks() -> TestResult {
    let root = tempfile::tempdir()?;
    let outside = tempfile::tempdir()?;
    std::fs::write(outside.path().join("secret"), "outside")?;
    std::os::unix::fs::symlink(outside.path(), root.path().join("escape"))?;
    let path = root.path().to_str().ok_or("invalid path")?;
    let mut files = Files::default();
    for path_to_read in ["../secret", "escape/secret", "/etc/passwd"] {
        assert!(
            files
                .dispatch(
                    "owner",
                    path,
                    None,
                    &F::Read {
                        path: path_to_read.into(),
                        offset: 0,
                        revision: None
                    }
                )
                .is_err()
        );
    }
    assert!(
        files
            .dispatch(
                "owner",
                path,
                None,
                &F::BeginWrite {
                    path: "escape/created".into(),
                    revision: None,
                    length: 0
                }
            )
            .is_err()
    );
    assert!(!outside.path().join("created").exists());
    assert!(
        files
            .dispatch("owner", path, None, &F::Remove { path: ".".into() })
            .is_err()
    );
    Ok(())
}

mod git_regression;
mod workspace;
