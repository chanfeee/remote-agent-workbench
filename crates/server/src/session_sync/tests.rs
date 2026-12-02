use super::*;
use cap_std::fs::MetadataExt;
use sha2::{Digest, Sha256};
use std::os::unix::fs::symlink;

type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

#[path = "lock_tests.rs"]
mod lock_tests;

struct Fixture {
    _temp: tempfile::TempDir,
    dir: String,
    sync: SessionSync,
}

impl Fixture {
    fn new() -> TestResult<Self> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().canonicalize()?.join("shared");
        Ok(Self {
            _temp: temp,
            dir: dir.to_str().ok_or("sync directory is not UTF-8")?.into(),
            sync: SessionSync::default(),
        })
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
        serde_json::from_value(value).checked("TEST_RESPONSE", "invalid upload token")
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
        serde_json::from_value(value).checked("TEST_RESPONSE", "invalid sync manifest")
    }

    fn push(
        &mut self,
        bytes: &[u8],
        expected_revision: Option<u64>,
    ) -> Result<SyncedSessionManifest> {
        let token = self.start(manifest(bytes), expected_revision)?;
        self.write(&token, bytes)?;
        self.commit(token)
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
        serde_json::from_value(value).checked("TEST_RESPONSE", "invalid sync chunk")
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

fn assert_fault<T>(result: Result<T>, code: &str) {
    let fault = result.err();
    assert_eq!(
        fault.as_ref().map(|fault| fault.code.as_str()),
        Some(code),
        "{fault:?}"
    );
}

#[test]
fn push_list_and_chunked_pull_use_only_the_committed_files() -> TestResult {
    let mut fixture = Fixture::new()?;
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
    assert_fault(fixture.read(0, Some(2)), "SYNC_REVISION_CONFLICT");
    assert_fault(
        fixture.start(manifest(b"stale"), None),
        "SYNC_REVISION_CONFLICT",
    );
    assert!(
        fixture
            .read(contents.len() as u64, Some(1))?
            .bytes
            .is_empty()
    );
    let files = std::fs::read_dir(&fixture.dir)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<std::io::Result<std::collections::BTreeSet<_>>>()?;
    assert_eq!(
        files.into_iter().collect::<Vec<_>>(),
        [
            ".thread-1.sync.lock",
            "thread-1.manifest.json",
            "thread-1.rollout.jsonl"
        ]
        .map(std::ffi::OsString::from)
    );
    let raw = std::fs::read(std::path::Path::new(&fixture.dir).join("thread-1.manifest.json"))?;
    assert_eq!(
        serde_json::from_slice::<SyncedSessionManifest>(&raw)?,
        saved
    );
    Ok(())
}

#[test]
fn lock_is_exclusive_and_releases_on_drop() -> TestResult {
    let fixture = Fixture::new()?;
    let dir = disk::root(Some(&fixture.dir))?;
    let paths = disk::Paths::new("thread-1")?;
    let lock = paths.lock(&dir)?;
    assert_eq!(
        dir.symlink_metadata(".thread-1.sync.lock")?.mode() & 0o777,
        0o600
    );
    assert_fault(paths.lock(&dir), "SYNC_BUSY");
    drop(lock);
    assert!(dir.symlink_metadata(".thread-1.sync.lock")?.is_file());
    let _lock = paths.lock(&dir)?;
    Ok(())
}

#[test]
fn directory_lock_is_exclusive_and_releases_on_drop() -> TestResult {
    let fixture = Fixture::new()?;
    let dir = disk::root(Some(&fixture.dir))?;
    let paths = disk::Paths::new("thread-1")?;
    let lock = paths.lock_directory(&dir)?;
    assert!(dir.symlink_metadata(".thread-1.sync.lock.d")?.is_dir());
    assert!(
        dir.symlink_metadata(".thread-1.sync.lock.d/owner.json")?
            .is_file()
    );
    assert_fault(paths.lock_directory(&dir), "SYNC_BUSY");
    drop(lock);
    assert!(!dir.exists(".thread-1.sync.lock.d/owner.json"));
    let _lock = paths.lock_directory(&dir)?;
    Ok(())
}

#[test]
fn lock_releases_on_process_exit() -> TestResult {
    const CHILD_DIR: &str = "REMOTE_CODEX_TEST_SYNC_LOCK_CHILD_DIR";
    let paths = disk::Paths::new("thread-1")?;
    if let Ok(path) = std::env::var(CHILD_DIR) {
        let dir = disk::root(Some(&path))?;
        let _lock = paths.lock(&dir)?;
        std::process::exit(0);
    }
    let fixture = Fixture::new()?;
    let dir = disk::root(Some(&fixture.dir))?;
    let child = std::process::Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "session_sync::tests::lock_releases_on_process_exit",
        ])
        .env(CHILD_DIR, &fixture.dir)
        .output()?;
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
    assert!(dir.symlink_metadata(".thread-1.sync.lock")?.is_file());
    let _lock = paths.lock(&dir)?;
    Ok(())
}

#[test]
fn lock_rejects_symlinks_and_directories() -> TestResult {
    let fixture = Fixture::new()?;
    let dir = disk::root(Some(&fixture.dir))?;
    let paths = disk::Paths::new("thread-1")?;
    let lock = ".thread-1.sync.lock";
    symlink("missing", std::path::Path::new(&fixture.dir).join(lock))?;
    assert_fault(paths.lock(&dir), "SYNC_INVALID_PATH");
    dir.remove_file(lock)?;
    dir.create_dir(lock)?;
    assert_fault(paths.lock(&dir), "SYNC_INVALID_PATH");
    Ok(())
}

#[test]
fn reconciles_committed_rollout_with_leftover_backup() -> TestResult {
    let mut fixture = Fixture::new()?;
    fixture.push(b"old", None)?;
    let saved = fixture.push(b"committed", Some(1))?;
    let backup = std::path::Path::new(&fixture.dir).join(".thread-1.rollout.jsonl.previous");
    std::fs::write(&backup, b"old")?;
    let read = fixture.read(0, Some(2))?;
    assert_eq!(read.manifest, saved);
    assert_eq!(read.bytes, b"committed");
    assert!(!backup.exists());
    std::fs::write(&backup, b"old")?;
    assert_eq!(fixture.push(b"new", Some(2))?.revision, 3);
    assert!(!backup.exists());
    Ok(())
}

#[test]
fn reconciles_uncommitted_rollout_from_backup() -> TestResult {
    let mut fixture = Fixture::new()?;
    let saved = fixture.push(b"committed", None)?;
    let dir = std::path::PathBuf::from(&fixture.dir);
    let rollout = dir.join("thread-1.rollout.jsonl");
    let backup = dir.join(".thread-1.rollout.jsonl.previous");
    for uncommitted in [None, Some(b"uncommitted")] {
        std::fs::rename(&rollout, &backup)?;
        if let Some(bytes) = uncommitted {
            std::fs::write(&rollout, bytes)?;
        }
        let read = fixture.read(0, Some(1))?;
        assert_eq!(read.manifest, saved);
        assert_eq!(read.bytes, b"committed");
        assert_eq!(std::fs::read(&rollout)?, b"committed");
        assert!(!backup.exists());
    }
    let token = fixture.start(manifest(b"next"), Some(1))?;
    fixture.write(&token, b"next")?;
    std::fs::rename(&rollout, &backup)?;
    assert_eq!(fixture.commit(token)?.revision, 2);
    assert_eq!(std::fs::read(&rollout)?, b"next");
    assert!(!backup.exists());
    Ok(())
}

#[test]
fn recovers_an_interrupted_first_publish_on_read_or_push() -> TestResult {
    let mut fixture = Fixture::new()?;
    let dir = disk::root(Some(&fixture.dir))?;
    let paths = disk::Paths::new("thread-1")?;
    dir.write(&paths.rollout, b"uncommitted")?;
    assert_fault(fixture.read(0, None), "SYNC_NOT_FOUND");
    assert!(!dir.exists(&paths.rollout));

    dir.write(&paths.rollout, b"uncommitted")?;
    assert_eq!(fixture.push(b"committed", None)?.revision, 1);
    assert_eq!(fixture.read(0, Some(1))?.bytes, b"committed");
    Ok(())
}

#[test]
fn leaves_unrecoverable_rollouts_in_place() -> TestResult {
    let mut fixture = Fixture::new()?;
    fixture.push(b"committed", None)?;
    let dir = std::path::PathBuf::from(&fixture.dir);
    let backup = dir.join(".thread-1.rollout.jsonl.previous");
    let rollout = dir.join("thread-1.rollout.jsonl");
    std::fs::write(&backup, b"backup")?;
    std::fs::write(&rollout, b"current")?;
    for missing_manifest in [false, true] {
        if missing_manifest {
            std::fs::remove_file(dir.join("thread-1.manifest.json"))?;
        }
        assert_fault(fixture.read(0, None), "OPERATION_OUTCOME_UNKNOWN");
        assert_eq!(std::fs::read(&backup)?, b"backup");
        assert_eq!(std::fs::read(&rollout)?, b"current");
    }
    Ok(())
}

#[test]
fn competing_commits_conflict_and_stale_pulls_cannot_mix_revisions() -> TestResult {
    let mut fixture = Fixture::new()?;
    let first = fixture.start(manifest(b"first"), None)?;
    let stale = fixture.start(manifest(b"stale"), None)?;
    fixture.write(&first, b"first")?;
    fixture.write(&stale, b"stale")?;
    fixture.commit(first)?;
    assert_fault(fixture.commit(stale), "SYNC_REVISION_CONFLICT");
    assert_fault(
        fixture.start(manifest(b"a"), None),
        "SYNC_REVISION_CONFLICT",
    );
    let update = fixture.start(manifest(b"second"), Some(1))?;
    fixture.write(&update, b"second")?;
    assert_eq!(fixture.commit(update)?.revision, 2);
    assert_fault(fixture.read(1, Some(1)), "SYNC_REVISION_CONFLICT");
    assert_eq!(fixture.read(0, Some(2))?.bytes, b"second");
    Ok(())
}

#[test]
fn rejects_bad_hashes_on_commit_and_pull() -> TestResult {
    let mut fixture = Fixture::new()?;
    let upload = fixture.start(manifest(b"abc"), None)?;
    fixture.write(&upload, b"bad")?;
    assert_fault(fixture.commit(upload), "SYNC_INTEGRITY_MISMATCH");
    let upload = fixture.start(manifest(b"abc"), None)?;
    fixture.write(&upload, b"abc")?;
    fixture.commit(upload)?;
    std::fs::write(
        std::path::Path::new(&fixture.dir).join("thread-1.rollout.jsonl"),
        b"bad",
    )?;
    assert_fault(fixture.read(0, None), "SYNC_INTEGRITY_MISMATCH");
    Ok(())
}

#[test]
fn rejects_traversal_symlinks_and_oversized_rollouts() -> TestResult {
    let mut fixture = Fixture::new()?;
    for id in ["../outside", "a/b", "a..b", "a\0b", "a\nb"] {
        let mut invalid = manifest(b"x");
        invalid.session_id = id.into();
        assert_fault(fixture.start(invalid, None), "SYNC_INVALID_ID");
    }
    let mut large = manifest(b"x");
    large.rollout_bytes = MAX_SYNC_ROLLOUT + 1;
    assert_fault(fixture.start(large, None), "SYNC_ROLLOUT_SIZE");
    let parent = fixture._temp.path().canonicalize()?;
    let target = tempfile::tempdir_in(&parent)?;
    symlink(target.path(), &fixture.dir)?;
    assert_fault(fixture.start(manifest(b"x"), None), "SYNC_INVALID_PATH");
    std::fs::remove_file(&fixture.dir)?;
    let root = disk::root(Some(&fixture.dir))?;
    drop(root);
    let target_file = target.path().join("outside");
    std::fs::write(&target_file, "outside")?;
    for file in ["thread-1.manifest.json", "thread-1.rollout.jsonl"] {
        let link = std::path::Path::new(&fixture.dir).join(file);
        symlink(&target_file, &link)?;
        assert_fault(fixture.start(manifest(b"x"), None), "SYNC_INVALID_PATH");
        std::fs::remove_file(link)?;
    }
    assert_eq!(std::fs::read_to_string(target_file)?, "outside");
    Ok(())
}
