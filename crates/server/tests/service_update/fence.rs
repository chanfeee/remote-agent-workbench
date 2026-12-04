use super::*;

#[tokio::test]
async fn legacy_shutdown_can_write_under_dotfile() -> TestResult {
    use remote_codex_protocol::{Call, Request, codec};
    use remote_codex_server::storage::Store;
    use tokio::{
        io::{AsyncWriteExt, BufReader},
        net::UnixListener,
        signal::unix::{SignalKind, signal},
    };

    const TEST: &str = "fence::legacy_shutdown_can_write_under_dotfile";
    const STATE: &str = "RC_TEST_SHUTDOWN_STATE";
    if let Some(root) = std::env::var_os(STATE) {
        let root = Path::new(&root);
        let store = Store::open(root).await?;
        let mut term = signal(SignalKind::terminate())?;
        let socket = paths::socket(root)?;
        let listener = UnixListener::bind(&socket)?;
        let (mut stream, _) = listener.accept().await?;
        let request = codec::Reader::new(BufReader::new(&mut stream))
            .next::<Call>()
            .await?;
        assert!(matches!(
            request.map(|call| call.request),
            Some(Request::Hello)
        ));
        let reply = hello(VERSION, &store.identity, "old-build", vec![])?;
        stream.write_all(reply.as_bytes()).await?;
        stream.write_all(b"\n").await?;
        drop(stream);

        term.recv().await;
        store.create_channel("shutdown-write", "fixture", 1).await?;
        store.mark_channel_lost("shutdown-write").await?;
        std::fs::remove_file(socket)?;
        return Ok(());
    }
    if !run_under_dotfile(TEST).await? {
        return Ok(());
    }

    let root = private_directory()?;
    let socket = paths::socket(root.path())?;
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", TEST, "--nocapture"])
        .env(STATE, root.path())
        .kill_on_drop(true)
        .spawn()?;
    wait_for_socket(&socket, &mut child).await?;
    let (identity, exit) =
        expect_replacement(root.path(), &socket, "new-build", &mut child).await?;
    assert!(exit.success());
    let store = Store::open(root.path()).await?;
    assert_eq!(identity.as_deref(), Some(store.identity.as_str()));
    let status = store.inspect_execution("fixture", "shutdown-write").await?;
    assert_eq!(status.reason.as_deref(), Some("executor_stopped"));
    Ok(())
}

#[tokio::test]
async fn update_fence_waits_for_retirement_and_rejects_new_work() -> TestResult {
    use remote_codex_protocol::{Call, ExecutionRuntime, RemoteConfig, Request, codec};
    use remote_codex_server::service::Service;
    use std::os::unix::fs::PermissionsExt;
    use tokio::{io::BufReader, net::UnixStream};

    if !run_under_dotfile("fence::update_fence_waits_for_retirement_and_rejects_new_work").await? {
        return Ok(());
    }
    let root = private_directory()?;
    let program = root.path().join("executor");
    std::fs::write(&program, "#!/bin/sh\nexec cat\n")?;
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700))?;
    let path = program
        .to_str()
        .ok_or("invalid test executable path")?
        .to_owned();
    let service = Service::open(root.path()).await?;
    let socket = paths::socket(root.path())?;
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let server = tokio::spawn(service.clone().serve(listener));
    let call = |request| Call {
        protocol: VERSION,
        id: uuid::Uuid::new_v4().to_string(),
        profile: "test".into(),
        expected_identity: Some(service.store.identity.clone()),
        request,
    };
    service
        .dispatch(&call(Request::Configure(RemoteConfig {
            revision: 1,
            values: [("execution.codex_path".into(), path.clone())].into(),
        })))
        .await?;
    let open = |channel| Request::OpenExecution {
        channel,
        runtime: ExecutionRuntime::Installed { path: path.clone() },
        revision: 1,
        mcp: vec![],
    };
    let channel = uuid::Uuid::new_v4().to_string();
    service.dispatch(&call(open(channel.clone()))).await?;
    assert!(
        service
            .dispatch(&call(Request::StopForUpdate))
            .await
            .is_err_and(|error| error.code == "SERVICE_UPDATE_BUSY")
    );
    service
        .dispatch(&call(Request::DetachExecution {
            channel: channel.clone(),
        }))
        .await?;
    service.dispatch(&call(Request::PrepareUpdate)).await?;
    tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            let mut stream = UnixStream::connect(&socket).await?;
            codec::write(&mut stream, &call(Request::StopForUpdate)).await?;
            match codec::Reader::new(BufReader::new(stream))
                .next::<Frame>()
                .await?
            {
                Some(Frame::Result(_)) => break,
                Some(Frame::Error(error)) if error.code == "SERVICE_UPDATE_BUSY" => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                _ => return Err("unexpected stop response".into()),
            }
        }
        service.shutdown_notified().await;
        assert!(
            service
                .dispatch(&call(open(uuid::Uuid::new_v4().to_string())))
                .await
                .is_err_and(|error| error.code == "SERVICE_UPDATE_BUSY")
        );
        let status = service.store.inspect_execution("test", &channel).await?;
        assert_eq!(status.reason.as_deref(), Some("executor_stopped"));
        service.shutdown().await;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    })
    .await??;
    server.abort();
    std::fs::remove_file(socket)?;
    assert!(!root.path().join("execution.sqlite3.lock").exists());
    Ok(())
}

#[tokio::test]
async fn update_fence_waits_for_file_and_session_uploads() -> TestResult {
    use remote_codex_protocol::{Call, FileRequest, Request, SyncedSessionManifest};
    use remote_codex_server::service::Service;

    let root = private_directory()?;
    let workspace = root.path().canonicalize()?;
    let workspace = workspace.to_str().ok_or("invalid test workspace")?;
    let state = root.path().join("state");
    let service = Service::open(&state).await?;
    let socket = paths::socket(&state)?;
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let server = tokio::spawn(service.clone().serve(listener));
    let assert_upload_wait = || async {
        let installation::Preparation::Waiting(activity) =
            installation::prepare(&state, &socket, "new-build").await?
        else {
            return Err("expected update to wait for an active upload".into());
        };
        assert_eq!(
            (activity.channels, activity.jobs, activity.transfers),
            (0, 0, 1)
        );
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    };
    let dispatch = |request| {
        let service = &service;
        async move {
            service
                .dispatch(&Call {
                    protocol: VERSION,
                    id: uuid::Uuid::new_v4().to_string(),
                    profile: "test".into(),
                    expected_identity: Some(service.store.identity.clone()),
                    request,
                })
                .await
        }
    };
    let file = |operation| Request::WorkspaceFiles {
        workspace: workspace.into(),
        expected_root: None,
        operation,
    };
    let begin_file = |path: &str| {
        file(FileRequest::BeginWrite {
            path: path.into(),
            revision: None,
            length: 5,
        })
    };
    let begin_sync = Request::BeginSyncPush {
        sync_dir: Some(format!("{workspace}/sync")),
        manifest: SyncedSessionManifest {
            session_id: "thread-1".into(),
            title: "Fixture session".into(),
            cwd: workspace.into(),
            created_at: 1,
            updated_at: 2,
            archived: false,
            execution_mode: "sandboxed".into(),
            codex_version: "1.0".into(),
            revision: 0,
            rollout_sha256: "a".repeat(64),
            rollout_bytes: 1,
            source_installation: "fixture".into(),
            synced_at: 0,
        },
        expected_revision: None,
    };

    let staged = dispatch(begin_file("note.txt")).await?;
    let token = staged["token"].as_str().ok_or("missing file token")?;
    assert_upload_wait().await?;
    let sync = serde_json::from_value(dispatch(begin_sync.clone()).await?)?;
    dispatch(file(FileRequest::WriteChunk {
        token: token.into(),
        offset: 0,
        bytes: b"draft".into(),
    }))
    .await?;
    dispatch(file(FileRequest::CommitWrite {
        token: token.into(),
    }))
    .await?;
    assert_eq!(
        std::fs::read_to_string(root.path().join("note.txt"))?,
        "draft"
    );
    assert_upload_wait().await?;
    dispatch(Request::CancelSyncPush { token: sync }).await?;
    dispatch(Request::StopForUpdate).await?;
    for request in [begin_file("after-fence.txt"), begin_sync] {
        assert!(
            dispatch(request)
                .await
                .is_err_and(|error| error.code == "SERVICE_UPDATE_BUSY")
        );
    }
    server.abort();
    service.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn cluster_retirement_keeps_waiting_status_when_sqlite_is_locked() -> TestResult {
    use remote_codex_protocol::{Call, Request, UPDATE_FENCE_CAPABILITY, codec};
    use tokio::{io::BufReader, net::UnixListener, sync::oneshot};

    if !run_under_dotfile("fence::cluster_retirement_keeps_waiting_status_when_sqlite_is_locked")
        .await?
    {
        return Ok(());
    }
    let root = private_directory()?;
    let root = root.path();
    let socket = paths::socket(root)?;
    let listener = UnixListener::bind(&socket)?;
    let mut db = legacy_database(root, SqliteConnectOptions::new().vfs("unix-dotfile")).await?;
    let response = hello(
        VERSION,
        "preserved-identity",
        "old-build",
        vec![
            CLUSTER_STORAGE_CAPABILITY.into(),
            IDLE_RETIREMENT_CAPABILITY.into(),
            UPDATE_FENCE_CAPABILITY.into(),
        ],
    )?;
    let (done, finished) = oneshot::channel();
    let supervisor = async {
        for (expected, response) in [
            (Request::Hello, serde_json::from_str::<Frame>(&response)?),
            (Request::PrepareUpdate, Frame::Result(json!({}))),
        ] {
            let (mut stream, _) = listener.accept().await?;
            let call = codec::Reader::new(BufReader::new(&mut stream))
                .next::<Call>()
                .await?
                .ok_or("missing update call")?;
            assert_eq!(
                std::mem::discriminant(&call.request),
                std::mem::discriminant(&expected)
            );
            codec::write(&mut stream, &response).await?;
        }
        let (mut stream, _) = listener.accept().await?;
        let call = codec::Reader::new(BufReader::new(&mut stream))
            .next::<Call>()
            .await?
            .ok_or("missing update fence call")?;
        assert!(matches!(call.request, Request::StopForUpdate));
        let tx = db.begin_with("BEGIN IMMEDIATE").await?;
        let busy = Fault::new(
            "SERVICE_UPDATE_BUSY",
            "Execution is active. Retry after active sessions finish.",
        );
        codec::write(&mut stream, &Frame::Error(busy)).await?;
        finished.await?;
        tx.rollback().await?;
        Ok(())
    };
    let prepare = async {
        let preparation = tokio::time::timeout(
            Duration::from_secs(8),
            installation::prepare(root, &socket, "new-build"),
        )
        .await??;
        done.send(()).map_err(|()| "fixture stopped early")?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(preparation)
    };
    let (preparation, ()) = tokio::try_join!(prepare, supervisor)?;
    let installation::Preparation::Waiting(activity) = preparation else {
        return Err("expected the last observed execution activity".into());
    };
    assert_eq!(
        (activity.channels, activity.jobs, activity.transfers),
        (1, 0, 0)
    );
    Ok(())
}
