use crate::{
    ClientError,
    application::{Client, ClientOptions},
    config::SecretRef,
    connection::SshEndpoint,
    session::{Session, SessionBinding},
    store::{LocalStore, Revision},
    workspace_lock::WorkspaceLock,
};
use std::path::Path;
type TestResult = Result<(), Box<dyn std::error::Error>>;

#[tokio::test]
async fn updating_connection_preserves_catalog_and_retires_old_password() -> crate::Result<()> {
    let root = tempfile::tempdir()?;
    let store = LocalStore::open(&root.path().join("state")).await?;
    let endpoint = SshEndpoint::parse("fixture.invalid", None)?;
    let server = store.save_connection(&endpoint, Some("fixture")).await?;
    store
        .save_connection(&endpoint, Some("other-fixture"))
        .await?;
    let binding = SessionBinding {
        server_id: server.id.clone(),
        remote_identity: "fixture-installation".into(),
        environment_id: "fixture-environment".into(),
        codex_home: "/fixture/codex".into(),
        codex_version: "0.153.4".into(),
        execution_mode: "sandboxed".into(),
        revision: 0,
        session: Session {
            id: "fixture-session".into(),
            title: "Saved session".into(),
            cwd: "/workspace".into(),
            created_at: 1,
            updated_at: 2,
            archived: false,
            state: "idle".into(),
        },
    };
    store.save_session(&binding).await?;
    store.remember_workspace(&server.id, "/workspace").await?;
    let revision = Revision { saved: 0 };
    let key = Path::new("/fixture/id");
    let config = Path::new("/fixture/ssh-config");
    store
        .set_ssh_options(&server.id, Some(key), Some(config))
        .await?;
    store
        .set_service_installation(&server, "/fixture/service", "/fixture/state", revision)
        .await?;
    store
        .acknowledge_config(&server.id, 0, &binding.remote_identity, "/fixture/state")
        .await?;
    let password = SecretRef::new("fixture-password")?;
    store
        .reserve_ssh_credential(&server.id, &password, "fixture-target")
        .await?;
    store
        .activate_ssh_credential(&server.id, None, &password)
        .await?;
    let next_endpoint = SshEndpoint::parse("next-fixture.invalid", Some(2222))?;

    assert!(matches!(
        store
            .update_connection(&server.id, "other-fixture", &next_endpoint)
            .await,
        Err(ClientError::NameConflict)
    ));
    assert_eq!(store.find_connection("fixture").await?.endpoint, endpoint);
    let (renamed, endpoint_changed) = store
        .update_connection(&server.id, "renamed-fixture", &endpoint)
        .await?;
    assert_eq!(renamed.name, "renamed-fixture");
    assert!(!endpoint_changed);
    let access = store.server_access(&server.id).await?;
    assert_eq!(
        access.service_executable.as_deref(),
        Some("/fixture/service")
    );
    assert_eq!(access.service_root.as_deref(), Some("/fixture/state"));
    assert_eq!(
        store
            .ssh_credential(&server.id)
            .await?
            .as_ref()
            .map(SecretRef::id),
        Some(password.id())
    );

    let (updated, endpoint_changed) = store
        .update_connection(&server.id, &renamed.name, &next_endpoint)
        .await?;
    assert!(endpoint_changed);
    assert_eq!(updated.id, server.id);
    assert_eq!(updated.endpoint, next_endpoint);
    assert_eq!(
        store.find_connection(&updated.name).await?.endpoint,
        next_endpoint
    );
    assert_eq!(store.workspaces(&updated.id).await?, ["/workspace"]);
    assert!(matches!(
        store
            .set_service_installation(&server, "/fixture/service", "/fixture/state", revision)
            .await,
        Err(ClientError::RevisionConflict)
    ));
    let access = store.server_access(&updated.id).await?;
    assert!(access.service_executable.is_none());
    assert!(access.service_root.is_none());
    assert_eq!(
        access.remote_identity.as_deref(),
        Some(binding.remote_identity.as_str())
    );
    assert_eq!(access.identity_file.as_deref(), Some(key));
    assert_eq!(access.ssh_config.as_deref(), Some(config));
    let saved = store.session_binding(&binding.session.id).await?;
    assert_eq!(saved.server_id, updated.id);
    assert_eq!(saved.remote_identity, binding.remote_identity);
    assert_eq!(saved.session.title, binding.session.title);
    let sessions = store.cached_sessions(Some(&updated.id), false).await?;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].server, updated.name);
    assert!(store.ssh_credential(&updated.id).await?.is_none());
    let retired = store.retired_credentials().await?;
    assert_eq!(retired.len(), 1);
    assert_eq!(retired[0].reference().id(), password.id());
    store.close().await;
    Ok(())
}

#[tokio::test]
async fn editing_server_catalog_allows_open_workspace_handles() -> crate::Result<()> {
    let root = tempfile::tempdir()?;
    let directory = root.path().join("state");
    let store = LocalStore::open(&directory).await?;
    let endpoint = SshEndpoint::parse("fixture.invalid", None)?;
    let server = store.save_connection(&endpoint, Some("fixture")).await?;
    let client = Client::open(ClientOptions {
        data_dir: Some(directory.clone()),
        ..Default::default()
    })
    .await?;
    let _workspace = WorkspaceLock::acquire(&directory, &server.id, Some("/workspace"), false)?;
    let updated = client
        .servers()
        .update(
            &server.name,
            "renamed-fixture",
            "next-fixture.invalid",
            None,
        )
        .await?;
    assert_eq!(updated.id, server.id);
    assert_eq!(updated.name, "renamed-fixture");
    assert_eq!(
        updated.endpoint,
        SshEndpoint::parse("next-fixture.invalid", None)?
    );
    client.close().await;
    store.close().await;
    Ok(())
}

#[tokio::test]
async fn activity_order_ignores_cache_writes_and_preserves_filters() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = LocalStore::open(&root.path().join("state")).await?;
    let dev = store
        .save_connection(&SshEndpoint::parse("dev", None)?, Some("dev"))
        .await?;
    let test = store
        .save_connection(&SshEndpoint::parse("test", None)?, Some("test"))
        .await?;
    for (id, owner, timestamp, archived) in [
        ("old", &dev.id, 100, false),
        ("b", &dev.id, 200, false),
        ("a", &dev.id, 200, false),
        ("unknown", &dev.id, 0, false),
        ("archived", &dev.id, 900, true),
        ("other", &test.id, 300, false),
    ] {
        let binding: SessionBinding = serde_json::from_value(serde_json::json!({
            "server_id":owner,"remote_identity":"test","environment_id":"test",
            "codex_home":"/local/.codex","codex_version":"0.153.4","execution_mode":"sandboxed","revision":0,
            "session":{"id":id,"title":id,"cwd":"/workspace","created_at":1,
                "updated_at":timestamp,"archived":archived,"state":"idle"}
        }))?;
        store.save_session(&binding).await?;
    }
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("state/state.sqlite3")),
    )
    .await?;
    sqlx::query("UPDATE local_sessions SET updated_at=CASE WHEN id='old' THEN 99999 ELSE 1 END")
        .execute(&pool)
        .await?;
    let ids = |entries: Vec<crate::session::CachedSession>| {
        entries
            .into_iter()
            .map(|e| e.session.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(store.cached_sessions(None, false).await?),
        ["other", "a", "b", "old", "unknown"]
    );
    assert_eq!(
        ids(store.cached_sessions(Some(&dev.id), false).await?),
        ["a", "b", "old", "unknown"]
    );
    assert_eq!(
        ids(store.cached_sessions(Some(&dev.id), true).await?),
        ["archived"]
    );
    let mut binding = store.session_binding("old").await?;
    binding.session.title = "Refreshed title".into();
    binding.codex_version = "1.2.3".into();
    assert!(store.update_session(&binding, || true).await?);
    assert!(!store.update_session(&binding, || true).await?);
    let saved = store.session_binding("old").await?;
    assert_eq!(saved.codex_version, binding.codex_version);
    assert_eq!(saved.session.title, binding.session.title);
    binding.session.title = "History refreshed".into();
    assert!(
        !store
            .save_summary(&binding.server_id, &binding.session, || false)
            .await?
    );
    assert_eq!(
        store.session_binding("old").await?.session.title,
        "Refreshed title"
    );
    assert!(
        store
            .save_summary(&binding.server_id, &binding.session, || true)
            .await?
    );
    assert!(
        !store
            .save_summary(&binding.server_id, &binding.session, || true)
            .await?
    );
    assert_eq!(
        store.session_binding("old").await?.codex_version,
        binding.codex_version
    );
    assert_eq!(
        ids(store.cached_sessions(Some(&dev.id), false).await?),
        ["a", "b", "old", "unknown"]
    );
    pool.close().await;
    store.close().await;
    Ok(())
}

#[tokio::test]
async fn session_bindings_and_message_times_survive_reopening_without_rebinding() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = LocalStore::open(&root.path().join("state")).await?;
    let first = store
        .save_connection(&SshEndpoint::parse("dev", None)?, Some("dev"))
        .await?;
    let second = store
        .save_connection(&SshEndpoint::parse("test", None)?, Some("test"))
        .await?;
    let mut binding = SessionBinding {
        server_id: first.id.clone(),
        remote_identity: "installation-one".into(),
        environment_id: "rc_dev".into(),
        codex_home: "/local/.codex".into(),
        codex_version: "0.153.4".into(),
        execution_mode: "sandboxed".into(),
        revision: 0,
        session: Session {
            id: "local-thread".into(),
            title: "Local history".into(),
            cwd: "/workspace".into(),
            created_at: 1,
            updated_at: 2,
            archived: false,
            state: "idle".into(),
        },
    };
    store.save_session(&binding).await?;
    store
        .remember_message("local-thread", "message", 123)
        .await?;
    store
        .remember_message("local-thread", "message", 456)
        .await?;
    store.close().await;
    let store = LocalStore::open(&root.path().join("state")).await?;
    let mut page = remote_codex_core::session::HistoryPage {
        session: store.session_binding("local-thread").await?.session,
        next_cursor: None,
        turns: vec![serde_json::from_value(
            serde_json::json!({"id":"turn", "status":"completed", "items":[
                {"id":"native", "client_id":"message", "kind":"userMessage", "text":"example"},
                {"id":"old", "kind":"userMessage", "text":"example"}
            ]}),
        )?],
    };
    store.message_times(&mut page).await?;
    assert_eq!(page.turns[0].items[0].sent_at, Some(123));
    assert_eq!(page.turns[0].items[1].sent_at, None);
    binding.server_id = second.id;
    assert!(store.save_session(&binding).await.is_err());
    binding.session.title = "Wrong server".into();
    assert!(
        !store
            .save_summary(&binding.server_id, &binding.session, || true)
            .await?
    );
    assert_eq!(
        store.session_binding("local-thread").await?.server_id,
        first.id
    );
    store.remove_server(&first.id).await?;
    binding.server_id = first.id;
    assert!(
        !store
            .save_summary(&binding.server_id, &binding.session, || true)
            .await?
    );
    assert!(store.cached_sessions(None, false).await?.is_empty());
    store.close().await;
    Ok(())
}
