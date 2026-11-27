use super::*;
use sha2::{Digest, Sha256};
use std::os::unix::fs::symlink;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

struct Fixture {
    _temp: tempfile::TempDir,
    dir: String,
    sync: SessionSync,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap().join("shared");
        Self {
            _temp: temp,
            dir: dir.to_str().unwrap().into(),
            sync: SessionSync::default(),
        }
    }

    fn start(
        &mut self,
        manifest: SyncedSessionManifest,
        expected_revision: Option<u64>,
    ) -> Result<String> {
        let value = self.sync.dispatch(
            "first",
            &Request::BeginSyncPush {
                sync_dir: Some(self.dir.clone()),
                manifest,
                expected_revision,
            },
        )?;
        Ok(serde_json::from_value(value).unwrap())
    }

    fn write(&mut self, token: &str, bytes: &[u8]) -> Result<()> {
        for (i, chunk) in bytes.chunks(SYNC_CHUNK).enumerate() {
            self.sync.dispatch(
                "first",
                &Request::WriteSyncChunk {
                    token: token.into(),
                    offset: (i * SYNC_CHUNK) as u64,
                    bytes: chunk.to_vec(),
                },
            )?;
        }
        Ok(())
    }

    fn commit(&mut self, token: String) -> Result<SyncedSessionManifest> {
        let value = self
            .sync
            .dispatch("first", &Request::CommitSyncPush { token })?;
        Ok(serde_json::from_value(value).unwrap())
    }

    fn read(&mut self, offset: u64, expected_revision: Option<u64>) -> Result<SyncChunk> {
        let value = self.sync.dispatch(
            "second",
            &Request::ReadSyncChunk {
                sync_dir: Some(self.dir.clone()),
                session_id: "thread-1".into(),
                offset,
                expected_revision,
            },
        )?;
        Ok(serde_json::from_value(value).unwrap())
    }
}

fn manifest(bytes: &[u8]) -> SyncedSessionManifest {
    SyncedSessionManifest {
        session_id: "thread-1".into(),
        title: "Synced".into(),
        cwd: "/project".into(),
        created_at: 1,
        updated_at: 2,
        archived: false,
        execution_mode: "sandboxed".into(),
        codex_version: "1.0".into(),
        revision: 99,
        rollout_sha256: format!("{:x}", Sha256::digest(bytes)),
        rollout_bytes: bytes.len() as u64,
        source_installation: "first".into(),
        synced_at: 0,
    }
}

#[test]
fn push_list_and_chunked_pull_use_only_the_committed_files() -> TestResult {
    let mut fixture = Fixture::new();
    let contents = vec![b'x'; 2 * SYNC_CHUNK + 17];
    let upload = fixture.start(manifest(&contents), None)?;
    fixture.write(&upload, &contents)?;
    let saved = fixture.commit(upload)?;
    assert_eq!(saved.revision, 1);
    assert!(saved.synced_at > 0);
    let mut other = SessionSync::default();
    for (workspace, expected) in [("/project", vec![saved.clone()]), ("/other", vec![])] {
        let result = other.dispatch(
            "another-installation",
            &Request::ListSyncedSessions {
                sync_dir: Some(fixture.dir.clone()),
                workspace: Some(workspace.into()),
            },
        )?;
        assert_eq!(
            serde_json::from_value::<Vec<SyncedSessionManifest>>(result)?,
            expected
        );
    }
    let mut received = Vec::new();
    for offset in [0, SYNC_CHUNK as u64, 2 * SYNC_CHUNK as u64] {
        let response = fixture.read(offset, Some(saved.revision))?;
        assert_eq!(response.manifest, saved);
        assert!(response.bytes.len() <= SYNC_CHUNK);
        received.extend(response.bytes);
    }
    assert_eq!(received, contents);
    assert!(
        fixture
            .read(contents.len() as u64, Some(1))?
            .bytes
            .is_empty()
    );
    let files = std::fs::read_dir(&fixture.dir)?
        .map(|entry| Ok(entry?.file_name().into_string().unwrap()))
        .collect::<std::io::Result<std::collections::BTreeSet<_>>>()?;
    assert_eq!(
        files.into_iter().collect::<Vec<_>>(),
        ["thread-1.manifest.json", "thread-1.rollout.jsonl"]
    );
    let raw = std::fs::read(std::path::Path::new(&fixture.dir).join("thread-1.manifest.json"))?;
    assert_eq!(
        serde_json::from_slice::<SyncedSessionManifest>(&raw)?,
        saved
    );
    Ok(())
}

#[test]
fn competing_commits_conflict_and_stale_pulls_cannot_mix_revisions() -> TestResult {
    let mut fixture = Fixture::new();
    let first = fixture.start(manifest(b"first"), None)?;
    let stale = fixture.start(manifest(b"stale"), None)?;
    fixture.write(&first, b"first")?;
    fixture.write(&stale, b"stale")?;
    fixture.commit(first)?;
    assert_eq!(
        fixture.commit(stale).unwrap_err().code,
        "SYNC_REVISION_CONFLICT"
    );
    assert_eq!(
        fixture.start(manifest(b"a"), None).unwrap_err().code,
        "SYNC_REVISION_CONFLICT"
    );
    let update = fixture.start(manifest(b"second"), Some(1))?;
    fixture.write(&update, b"second")?;
    assert_eq!(fixture.commit(update)?.revision, 2);
    assert_eq!(
        fixture.read(1, Some(1)).err().unwrap().code,
        "SYNC_REVISION_CONFLICT"
    );
    assert_eq!(fixture.read(0, Some(2))?.bytes, b"second");
    Ok(())
}

#[test]
fn rejects_bad_hashes_on_commit_and_pull() -> TestResult {
    let mut fixture = Fixture::new();
    let upload = fixture.start(manifest(b"abc"), None)?;
    fixture.write(&upload, b"bad")?;
    assert_eq!(
        fixture.commit(upload).unwrap_err().code,
        "SYNC_INTEGRITY_MISMATCH"
    );
    let upload = fixture.start(manifest(b"abc"), None)?;
    fixture.write(&upload, b"abc")?;
    fixture.commit(upload)?;
    std::fs::write(
        std::path::Path::new(&fixture.dir).join("thread-1.rollout.jsonl"),
        b"bad",
    )?;
    assert_eq!(
        fixture.read(0, None).err().unwrap().code,
        "SYNC_INTEGRITY_MISMATCH"
    );
    Ok(())
}

#[test]
fn rejects_traversal_symlinks_and_oversized_rollouts() -> TestResult {
    let mut fixture = Fixture::new();
    for id in ["../outside", "a/b", "a..b", "a\0b", "a\nb"] {
        let mut invalid = manifest(b"x");
        invalid.session_id = id.into();
        assert_eq!(
            fixture.start(invalid, None).unwrap_err().code,
            "SYNC_INVALID_ID"
        );
    }
    let mut large = manifest(b"x");
    large.rollout_bytes = MAX_SYNC_ROLLOUT + 1;
    assert_eq!(
        fixture.start(large, None).unwrap_err().code,
        "SYNC_ROLLOUT_SIZE"
    );
    let parent = fixture._temp.path().canonicalize()?;
    let target = tempfile::tempdir_in(&parent)?;
    symlink(target.path(), &fixture.dir)?;
    assert_eq!(
        fixture.start(manifest(b"x"), None).unwrap_err().code,
        "SYNC_INVALID_PATH"
    );
    std::fs::remove_file(&fixture.dir)?;
    let root = disk::root(Some(&fixture.dir))?;
    drop(root);
    let target_file = target.path().join("outside");
    std::fs::write(&target_file, "outside")?;
    for file in ["thread-1.manifest.json", "thread-1.rollout.jsonl"] {
        let link = std::path::Path::new(&fixture.dir).join(file);
        symlink(&target_file, &link)?;
        assert_eq!(
            fixture.start(manifest(b"x"), None).unwrap_err().code,
            "SYNC_INVALID_PATH"
        );
        std::fs::remove_file(link)?;
    }
    assert_eq!(std::fs::read_to_string(target_file)?, "outside");
    Ok(())
}
