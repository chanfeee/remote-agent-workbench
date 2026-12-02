use super::*;
use crate::{
    config::{ConfigInput, ConfigLayer, resolve},
    connection::SshEndpoint,
};
use std::{fs, io::Write};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;
const NATIVE: &[u8] = b"{\"type\":\"session_meta\",\"payload\":{\"id\":\"thread-1\"}}\n";
const DEVICE_A: &[u8] = b"{\"type\":\"session_meta\",\"payload\":{\"id\":\"thread-1\"}}\n{\"type\":\"event\",\"payload\":{\"text\":\"device A\"}}\n";
const DEVICE_A_EDIT: &[u8] = b"{\"type\":\"session_meta\",\"payload\":{\"id\":\"thread-1\"}}\n{\"type\":\"event\",\"payload\":{\"text\":\"device A edit\"}}\n";
const DEVICE_B: &[u8] = b"{\"type\":\"session_meta\",\"payload\":{\"id\":\"thread-1\"}}\n{\"type\":\"event\",\"payload\":{\"text\":\"device B\"}}\n";

fn stage(home: &Path, bytes: &[u8]) -> std::io::Result<rollout::StagedRollout> {
    let mut file = tempfile::NamedTempFile::new_in(home)?;
    file.write_all(bytes)?;
    Ok(rollout::StagedRollout {
        file,
        sha256: format!("{:x}", Sha256::digest(bytes)),
    })
}

fn manifest(bytes: &[u8]) -> SyncedSessionManifest {
    SyncedSessionManifest {
        session_id: "thread-1".into(),
        title: "Imported".into(),
        cwd: "/project".into(),
        created_at: 1_700_000_000,
        updated_at: 1_700_000_010,
        archived: false,
        execution_mode: "sandboxed".into(),
        codex_version: "1.0".into(),
        revision: 1,
        rollout_sha256: format!("{:x}", Sha256::digest(bytes)),
        rollout_bytes: bytes.len() as u64,
        source_installation: "other-client".into(),
        synced_at: 10,
    }
}

#[test]
fn rollout_discovery_checks_the_native_id_in_both_roots() -> TestResult {
    let home = tempfile::tempdir()?;
    let sessions = home.path().join("sessions/2023/11/14");
    fs::create_dir_all(&sessions)?;
    let wrong = sessions.join("rollout-old-thread-1.jsonl");
    fs::write(
        &wrong,
        b"{\"type\":\"session_meta\",\"payload\":{\"id\":\"different\"}}\n",
    )?;
    assert!(rollout::find(home.path(), "thread-1")?.is_none());
    let archived = home.path().join("archived_sessions");
    fs::create_dir(&archived)?;
    let path = archived.join("rollout-saved-thread-1.jsonl");
    fs::write(&path, NATIVE)?;
    assert_eq!(rollout::find(home.path(), "thread-1")?, Some(path));
    let duplicate = sessions.join("rollout-new-thread-1.jsonl");
    fs::write(&duplicate, NATIVE)?;
    assert!(rollout::find(home.path(), "thread-1").is_err());
    Ok(())
}

#[tokio::test]
async fn import_verifies_before_replacing_and_records_the_current_binding() -> TestResult {
    let temp = tempfile::tempdir()?;
    let home = temp.path().join("codex");
    fs::create_dir(&home)?;
    let store = LocalStore::open(&temp.path().join("state")).await?;
    let server = store
        .save_connection(&SshEndpoint::parse("dev", None)?, Some("dev"))
        .await?;
    let revision = store.config_snapshot(&server.id).await?.revision;
    store
        .set_config(
            &server.id,
            "execution.mode",
            ConfigInput::Plain("unrestricted"),
            revision,
        )
        .await?;
    let config = store.config_snapshot(&server.id).await?;
    let metadata = manifest(NATIVE);
    let path = receipt::path(&store.directory, &server.id, None, &home, "thread-1");
    let bound = binding(
        &home,
        &server.id,
        "this-server-identity",
        &config,
        &metadata,
    )?;
    install(
        &store,
        home.clone(),
        bound,
        metadata.clone(),
        stage(&home, NATIVE)?,
        &path,
        ImportPolicy::Reject(None),
    )
    .await?;
    let destination = home.join("sessions/2023/11/14/rollout-2023-11-14T22-13-20-thread-1.jsonl");
    assert_eq!(fs::read(&destination)?, NATIVE);
    let saved = store.session_binding("thread-1").await?;
    assert_eq!(saved.server_id, server.id);
    assert_eq!(saved.remote_identity, "this-server-identity");
    assert_eq!(
        saved.environment_id,
        format!("rc_{}", server.id.replace('-', ""))
    );
    assert_eq!(Path::new(&saved.codex_home), home);
    assert_eq!(saved.execution_mode, "unrestricted");
    assert_eq!(saved.revision, config.revision.saved);
    assert_eq!(store.workspaces(&server.id).await?, ["/project"]);
    assert!(receipt::load(&path)?.is_some_and(|receipt| receipt.matches(&metadata)));
    let wrong = b"{\"type\":\"session_meta\",\"payload\":{\"id\":\"wrong\"}}\n";
    for manifest in [&metadata, &manifest(wrong)] {
        let result = rollout::import(&home, manifest, stage(&home, wrong)?, ImportPolicy::Replace);
        assert_eq!(
            result.as_ref().err().map(ClientError::code),
            Some("SYNC_INTEGRITY_MISMATCH")
        );
    }
    assert_eq!(fs::read(&destination)?, NATIVE);
    let parent = destination
        .parent()
        .ok_or("rollout has no parent directory")?;
    assert_eq!(fs::read_dir(parent)?.count(), 1);
    Ok(())
}

#[tokio::test]
async fn two_device_divergence_requires_an_explicit_safe_pull_choice() -> TestResult {
    let temp = tempfile::tempdir()?;
    let home = temp.path().join("codex");
    fs::create_dir(&home)?;
    let store = LocalStore::open(&temp.path().join("state")).await?;
    let server = store
        .save_connection(&SshEndpoint::parse("dev", None)?, Some("dev"))
        .await?;
    let config = store.config_snapshot(&server.id).await?;
    let first = manifest(DEVICE_A);
    rollout::import(
        &home,
        &first,
        stage(&home, DEVICE_A)?,
        ImportPolicy::Reject(None),
    )?
    .commit();
    let path = rollout::find(&home, "thread-1")?.ok_or("local rollout was not installed")?;
    fs::write(&path, DEVICE_A_EDIT)?;
    let mut bound = binding(&home, &server.id, "identity", &config, &first)?;
    bound.session.title = "Local rename".into();
    bound.session.cwd = "/local-project".into();
    bound.session.archived = true;
    bound.session.updated_at += 10;
    store.save_session(&bound).await?;
    let local = store.session_binding(&first.session_id).await?.session;
    let receipt_path = receipt::path(&store.directory, &server.id, None, &home, &first.session_id);
    receipt::save(&receipt_path, &first)?;

    let mut remote = manifest(DEVICE_B);
    remote.revision = 2;
    remote.source_installation = "device-b-installation".into();
    remote.synced_at = 20;
    let seen = receipt::load(&receipt_path)?.ok_or("shared receipt is missing")?;
    let snapshot = LocalSnapshot::read(path.clone())?;
    let state = catalog::compare(None, &snapshot, &remote, Some(&seen));
    assert_eq!(state, SessionSyncState::Diverged);
    assert_eq!(serde_json::to_value(state)?, "diverged");

    let rejected = import_policy(
        None,
        Some(snapshot),
        &remote,
        Some(&seen),
        SyncPullConflict::default(),
        &store.directory,
    );
    assert_eq!(
        rejected.as_ref().err().map(ClientError::code),
        Some("SYNC_LOCAL_CONFLICT")
    );
    assert_eq!(fs::read(&path)?, DEVICE_A_EDIT);

    let keep_backup = import_policy(
        Some(&local),
        rollout::snapshot(&home, "thread-1")?,
        &remote,
        Some(&seen),
        SyncPullConflict::KeepLocalBackup,
        &store.directory,
    )?;
    install(
        &store,
        home.clone(),
        binding(&home, &server.id, "identity", &config, &remote)?,
        remote.clone(),
        stage(&home, DEVICE_B)?,
        &receipt_path,
        keep_backup,
    )
    .await?;
    assert_eq!(fs::read(&path)?, DEVICE_B);
    let backups = store.directory.join("session-sync/backups");
    let backup_files: Vec<_> = fs::read_dir(&backups)?.collect::<std::io::Result<_>>()?;
    assert_eq!(backup_files.len(), 2);
    let rollout_backup = backup_files
        .iter()
        .map(fs::DirEntry::path)
        .find(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .ok_or("missing rollout backup")?;
    assert_eq!(fs::read(&rollout_backup)?, DEVICE_A_EDIT);
    let metadata_backup = rollout_backup.with_extension("meta.json");
    let metadata: serde_json::Value = serde_json::from_slice(&fs::read(&metadata_backup)?)?;
    assert_eq!(
        metadata,
        serde_json::json!({
            "session_id": "thread-1",
            "title": "Local rename",
            "cwd": "/local-project",
            "archived": true,
            "updated_at": first.updated_at + 10,
        })
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(metadata_backup)?.permissions().mode() & 0o777,
            0o600
        );
    }

    fs::write(&path, DEVICE_A_EDIT)?;
    rollout::import(
        &home,
        &remote,
        stage(&home, DEVICE_B)?,
        ImportPolicy::Replace,
    )?
    .commit();
    assert_eq!(fs::read(&path)?, DEVICE_B);
    assert_eq!(fs::read_dir(backups)?.count(), 2);
    Ok(())
}

#[tokio::test]
async fn safe_pull_accepts_remote_turns_and_rejects_local_metadata_edits() -> TestResult {
    let temp = tempfile::tempdir()?;
    let home = temp.path();
    let store = LocalStore::open(&home.join("state")).await?;
    let server = store
        .save_connection(&SshEndpoint::parse("dev", None)?, Some("dev"))
        .await?;
    let config = store.config_snapshot(&server.id).await?;
    let first = manifest(DEVICE_A);
    let receipt_path = receipt::path(&store.directory, &server.id, None, home, &first.session_id);
    let bound = binding(home, &server.id, "identity", &config, &first)?;
    install(
        &store,
        home.to_owned(),
        bound,
        first.clone(),
        stage(home, DEVICE_A)?,
        &receipt_path,
        ImportPolicy::Reject(None),
    )
    .await?;
    let bound = store.session_binding(&first.session_id).await?;
    let seen = receipt::load(&receipt_path)?.ok_or("missing sync receipt")?;
    fs::write(
        &receipt_path,
        serde_json::to_vec(&serde_json::json!({
            "revision": first.revision,
            "sha256": first.rollout_sha256,
        }))?,
    )?;
    let legacy = receipt::load(&receipt_path)?.ok_or("missing legacy sync receipt")?;
    let receipts = [("current", &seen), ("legacy", &legacy)];
    let mut remote = manifest(DEVICE_B);
    remote.revision = 2;
    remote.updated_at = first.updated_at + 10;
    let snapshot = rollout::snapshot(home, &first.session_id)?.ok_or("missing local rollout")?;
    for (format, seen) in receipts {
        assert_eq!(
            catalog::compare(Some(&bound.session), &snapshot, &remote, Some(seen)),
            SessionSyncState::RemoteNewer,
            "{format} receipt"
        );
    }
    let safe_policy = import_policy(
        Some(&bound.session),
        Some(snapshot),
        &remote,
        Some(&legacy),
        SyncPullConflict::default(),
        &store.directory,
    )?;
    let mut edited = bound.session;
    edited.title = "Local rename".into();
    edited.archived = true;
    for (format, seen) in receipts {
        let snapshot =
            rollout::snapshot(home, &first.session_id)?.ok_or("missing local rollout")?;
        assert!(snapshot.matches_manifest(&first));
        assert_eq!(
            catalog::compare(Some(&edited), &snapshot, &remote, Some(seen)),
            SessionSyncState::Diverged,
            "{format} receipt"
        );
        let rejected = import_policy(
            Some(&edited),
            Some(snapshot),
            &remote,
            Some(seen),
            SyncPullConflict::default(),
            &store.directory,
        );
        assert_eq!(
            rejected.as_ref().err().map(ClientError::code),
            Some("SYNC_LOCAL_CONFLICT"),
            "{format} receipt"
        );
    }
    install(
        &store,
        home.to_owned(),
        binding(home, &server.id, "identity", &config, &remote)?,
        remote.clone(),
        stage(home, DEVICE_B)?,
        &receipt_path,
        safe_policy,
    )
    .await?;
    let imported = store.session_binding(&first.session_id).await?;
    assert_eq!(imported.session.updated_at, remote.updated_at);
    Ok(())
}

#[test]
fn reject_import_preserves_rollout_edited_during_download() -> TestResult {
    let temp = tempfile::tempdir()?;
    let home = temp.path();
    rollout::import(
        home,
        &manifest(DEVICE_A),
        stage(home, DEVICE_A)?,
        ImportPolicy::Reject(None),
    )?
    .commit();
    let path = rollout::find(home, "thread-1")?.ok_or("missing local rollout")?;
    let expected = rollout::snapshot(home, "thread-1")?;
    fs::write(&path, DEVICE_A_EDIT)?;

    let result = rollout::import(
        home,
        &manifest(DEVICE_B),
        stage(home, DEVICE_B)?,
        ImportPolicy::Reject(expected),
    );
    assert_eq!(
        result.as_ref().err().map(ClientError::code),
        Some("SYNC_LOCAL_CONFLICT")
    );
    assert_eq!(fs::read(path)?, DEVICE_A_EDIT);
    Ok(())
}

#[test]
fn pull_rejects_a_manifest_outside_the_confirmed_revision() -> TestResult {
    let mut remote = manifest(DEVICE_B);
    remote.revision = 2;
    assert_eq!(
        validate_revision(&remote, Some(1))
            .as_ref()
            .err()
            .map(ClientError::code),
        Some("SYNC_REVISION_CONFLICT")
    );
    validate_revision(&remote, Some(2))?;
    validate_revision(&remote, None)?;
    Ok(())
}

#[tokio::test]
async fn failed_store_persistence_restores_the_previous_rollout() -> TestResult {
    let temp = tempfile::tempdir()?;
    let home = temp.path().join("codex");
    fs::create_dir(&home)?;
    let store = LocalStore::open(&temp.path().join("state")).await?;
    let server = store
        .save_connection(&SshEndpoint::parse("dev", None)?, Some("dev"))
        .await?;
    let config = store.config_snapshot(&server.id).await?;
    let first = manifest(DEVICE_A);
    rollout::import(
        &home,
        &first,
        stage(&home, DEVICE_A)?,
        ImportPolicy::Reject(None),
    )?
    .commit();
    let receipt_path = receipt::path(&store.directory, &server.id, None, &home, "thread-1");
    let mut bound = binding(
        &home,
        &server.id,
        "this-server-identity",
        &config,
        &manifest(DEVICE_B),
    )?;
    bound.server_id = "missing-server".into();
    let result = install(
        &store,
        home.clone(),
        bound,
        manifest(DEVICE_B),
        stage(&home, DEVICE_B)?,
        &receipt_path,
        ImportPolicy::Reject(rollout::snapshot(&home, "thread-1")?),
    )
    .await;
    assert!(result.is_err());
    let path = rollout::find(&home, "thread-1")?.ok_or("previous rollout was not restored")?;
    assert_eq!(fs::read(path)?, DEVICE_A);
    assert!(matches!(
        store.session_binding("thread-1").await,
        Err(ClientError::NotFound)
    ));
    Ok(())
}

#[test]
fn operations_require_opt_in_and_a_capable_service() -> TestResult {
    let mut layer = ConfigLayer::new();
    assert_eq!(
        sync_dir(&resolve(&layer)?)
            .as_ref()
            .err()
            .map(ClientError::code),
        Some("SESSION_SYNC_DISABLED")
    );
    layer.set("session_sync.enabled", ConfigInput::Plain("true"))?;
    assert_eq!(sync_dir(&resolve(&layer)?)?, None);
    assert!(
        layer
            .set("session_sync.dir", ConfigInput::Plain("relative"))
            .is_err()
    );
    layer.set("session_sync.dir", ConfigInput::Plain("/shared/store/"))?;
    assert_eq!(
        sync_dir(&resolve(&layer)?)?.as_deref(),
        Some("/shared/store")
    );
    assert_eq!(
        require_capability(&[])
            .as_ref()
            .err()
            .map(ClientError::code),
        Some("SERVICE_UPDATE_REQUIRED")
    );
    require_capability(&[SESSION_SYNC_CAPABILITY.into()])?;
    Ok(())
}
