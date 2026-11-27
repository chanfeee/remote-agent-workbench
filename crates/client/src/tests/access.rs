use crate::{
    connection::SshEndpoint,
    store::{LocalStore, Revision},
};
use std::path::Path;

#[tokio::test]
async fn late_status_and_sync_cannot_overwrite_connection_updates()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let state = root.path().join("state");
    let first = LocalStore::open(&state).await?;
    let id = first
        .save_connection(&SshEndpoint::parse("dev.example", None)?, Some("dev"))
        .await?
        .id;
    first
        .set_ssh_options(
            &id,
            Some(Path::new("/old-key")),
            Some(Path::new("/ssh/config")),
        )
        .await?;
    first
        .set_service_installation(&id, "/old-service", "/custom-root", Revision { saved: 0 })
        .await?;
    let second = LocalStore::open(&state).await?;
    // The first process remains alive while another changes connection and install data.
    second
        .set_managed_key(&id, Path::new("/new-key"), "new-public-key")
        .await?;
    second
        .set_service_installation(&id, "/new-service", "/default-root", Revision { saved: 0 })
        .await?;
    second
        .acknowledge_config(&id, 2, "remote-identity", "/custom-root")
        .await?;
    first
        .acknowledge_config(&id, 1, "remote-identity", "/custom-root")
        .await?;
    first.mark_health(&id, "unavailable", 1).await?;
    let access = first.server_access(&id).await?;
    assert_eq!(access.identity_file.as_deref(), Some(Path::new("/new-key")));
    assert_eq!(access.ssh_config.as_deref(), Some(Path::new("/ssh/config")));
    assert_eq!(access.managed_public_key.as_deref(), Some("new-public-key"));
    assert_eq!(access.service_executable.as_deref(), Some("/new-service"));
    assert_eq!(access.service_root.as_deref(), Some("/custom-root"));
    assert_eq!(access.applied_revision, Some(2));
    assert_eq!(access.health, "ready");
    assert!(
        first
            .acknowledge_config(&id, 3, "other-identity", "/custom-root")
            .await
            .is_err()
    );
    second.remove_server(&id).await?;
    assert!(first.mark_health(&id, "ready", 2).await.is_err());
    assert!(first.list_connections().await?.is_empty());
    first.close().await;
    second.close().await;
    Ok(())
}

#[tokio::test]
async fn service_data_dir_redirects_failed_setup_and_preserves_a_verified_installation()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::config::ConfigInput;

    let root = tempfile::tempdir()?;
    let store = LocalStore::open(&root.path().join("state")).await?;
    let id = store
        .save_connection(&SshEndpoint::parse("node.example", None)?, Some("node"))
        .await?
        .id;
    let initial = Revision { saved: 0 };
    store
        .set_service_installation(&id, "/old-program", "/old-state", initial)
        .await?;
    let changed = store
        .set_config(
            &id,
            "service.data_dir",
            ConfigInput::Plain("/var/tmp/rc-test/"),
            initial,
        )
        .await?;
    let access = store.server_access(&id).await?;
    assert!(access.service_root.is_none() && access.service_executable.is_none());
    assert!(
        store
            .set_service_installation(&id, "/old-program", "/old-state", initial)
            .await
            .is_err()
    );
    assert_eq!(
        store
            .config_snapshot(&id)
            .await?
            .effective
            .service_data_dir(),
        Some("/var/tmp/rc-test")
    );
    let state = "/var/tmp/rc-test/execution-v3";
    store
        .set_service_installation(&id, "/new-program", state, changed)
        .await?;
    assert!(
        store
            .acknowledge_config(&id, changed.saved, "old-identity", "/old-state")
            .await
            .is_err()
    );
    store
        .acknowledge_config(&id, changed.saved, "new-identity", state)
        .await?;
    assert!(
        store
            .unset_config(&id, "service.data_dir", changed)
            .await
            .is_err()
    );
    assert_eq!(
        store.server_access(&id).await?.service_root.as_deref(),
        Some(state)
    );
    Ok(())
}
