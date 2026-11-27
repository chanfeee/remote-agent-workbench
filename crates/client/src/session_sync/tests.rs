use super::*;
use crate::{
    config::{ConfigInput, ConfigLayer, resolve},
    connection::SshEndpoint,
};
use std::fs;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;
const NATIVE: &[u8] = b"{\"type\":\"session_meta\",\"payload\":{\"id\":\"thread-1\"}}\n";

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
        NATIVE.to_vec(),
        &path,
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
        let result = rollout::import(&home, manifest, wrong);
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
