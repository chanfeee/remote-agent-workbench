use super::{
    ExecutionRoute,
    relay::{self, ShellChangesSink},
};
use crate::{
    connection::SshEndpoint,
    local::{approvals::Approvals, permissions::Permissions},
    remote::{Remote, recovery::Recovery},
    ssh::{ConnectOptions, SshTransport, TEST_SSH, test_executable},
    store::{LocalStore, ServerAccess},
};
use futures_util::SinkExt;
use remote_codex_protocol::{ExecutionRuntime, Request, VERSION};
use serde_json::{Value, json};
use std::{error::Error, future::Future, pin::Pin, sync::Arc, time::Duration};
use tokio::{
    net::TcpListener,
    sync::{broadcast, watch},
};
use tokio_tungstenite::{accept_async, connect_async, tungstenite::Message};

type TestResult<T = ()> = std::result::Result<T, Box<dyn Error>>;
type RelayFuture<'a> = Pin<Box<dyn Future<Output = crate::Result<()>> + 'a>>;

const CHANNEL: &str = "9c18b7e7-37a6-48e5-8d0b-4a1848c9f318";
const CURSOR: i64 = 22;

/// Drive the real bridge relay and SSH/app-server framing with a local TEST_SSH
/// fixture: the alias resolves A, then B after the original master is cut, and
/// a user Retry creates a separate route back to A.
#[tokio::test]
async fn node_retry_keeps_execution_and_shared_transport_on_their_owners() -> TestResult {
    let directory = tempfile::Builder::new()
        .prefix("raw-cluster-route-")
        .tempdir()?;
    let root = directory.path();
    let program = root.join("fake-ssh");
    test_executable(&program, &fixture_ssh_script(VERSION))?;
    std::fs::write(root.join("next-node"), "node-a\n")?;

    let store = LocalStore::open(&root.join("client-state")).await?;
    let endpoint = SshEndpoint::parse("fixture.cluster-alias", None)?;
    let server = store
        .save_connection(&endpoint, Some("cluster-fixture"))
        .await?;
    let access = ServerAccess {
        service_executable: Some("/fixture/remote-codex-server".into()),
        service_root: Some("/fixture/service-data".into()),
        ..Default::default()
    };
    let recovery = Arc::new(Recovery::new(store.clone(), server.id.clone()));
    let options = ConnectOptions {
        config: Some("/dev/null".into()),
        batch: true,
        ..Default::default()
    };

    TEST_SSH
        .scope(program, async {
            let ssh = Arc::new(SshTransport::connect_with(options, &endpoint).await?);
            let remote =
                Arc::new(Remote::attach_shared(&store, server.clone(), access, ssh, false).await?);
            assert_eq!(remote.identity.hostname.as_deref(), Some("node-a"));
            let profile = remote.profile.clone();
            remote
                .call(Request::OpenExecution {
                    channel: CHANNEL.into(),
                    runtime: ExecutionRuntime::Installed {
                        path: "/fixture/codex".into(),
                    },
                    revision: 1,
                    mcp: Vec::new(),
                })
                .await?;

            let route = ExecutionRoute::new(remote.clone());
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let url = format!("ws://{}/fixture", listener.local_addr()?);
            let accept = async {
                let (stream, _) = listener.accept().await?;
                accept_async(stream).await
            };
            let (frontend, native) = tokio::join!(accept, connect_async(url));
            let frontend = frontend?;
            let (mut native, _) = native?;

            let (stop_tx, mut stopped) = watch::channel(false);
            let (shell_updates, _) = broadcast::channel(8);
            let context = super::BridgeSessionContext {
                store: store.clone(),
                approvals: Arc::new(Approvals::default()),
                permissions: Arc::new(Permissions::default()),
                recovery: recovery.clone(),
            };
            let shell_sink = ShellChangesSink::new(&store, &server.id, &shell_updates);
            let mut relay: RelayFuture<'_> = Box::pin(relay::run(
                frontend,
                &route,
                CHANNEL,
                &mut stopped,
                &context,
                &shell_sink,
                false,
            ));

            let cursor_event = next_text(&mut native, &mut relay).await?;
            assert_eq!(cursor_event["method"], "fixture/cursor");
            assert_eq!(cursor_event["params"]["cursor"], CURSOR);

            let request = json!({
                "id": "fixture-turn-request",
                "method": "turn/start",
                "params": {"threadId": "fixture-thread"}
            });
            native
                .send(Message::Text(request.to_string().into()))
                .await?;
            wait_for_path_while_running(
                root,
                "first-operation-seen",
                &mut relay,
                "the in-flight operation did not reach node A",
            )
            .await?;

            // Cut only this fixture's first master. The same alias now routes
            // the shared transport to B; no live host SSH or service is used.
            std::fs::write(root.join("next-node"), "node-b\n")?;
            std::fs::write(root.join("drop-master-1"), [])?;
            wait_for_path_while_running(
                root,
                "stopped-master-1",
                &mut relay,
                "the original fixture master did not stop",
            )
            .await?;
            wait_for_action_required(&recovery, &mut relay, "EXECUTION_ON_OTHER_NODE").await?;

            assert!(route.held());
            assert_eq!(remote.ssh.health(), crate::ssh::SshHealth::Healthy);
            assert_eq!(std::fs::read_to_string(root.join("master-count"))?, "3\n");
            assert_eq!(
                calls(root)?
                    .iter()
                    .filter(|call| call.method() == Some("open_execution"))
                    .count(),
                1,
                "automatic node probes must not open a replacement execution",
            );
            assert!(
                calls(root)?
                    .iter()
                    .all(|call| call.method() != Some("detach_execution")),
                "automatic node probes must not detach the original execution",
            );
            assert_eq!(execute_frames(root)?.len(), 1);
            assert!(
                Arc::ptr_eq(&route.current()?, &remote),
                "the route must remain on the original connection while Retry is pending",
            );

            // Retry authorizes a fresh alias lookup. The session route moves
            // back to A while the shared master used by other chats stays on B.
            std::fs::write(root.join("next-node"), "node-a\n")?;
            assert!(futures_util::poll!(&mut relay).is_pending());
            recovery.retry();
            wait_for_path_while_running(
                root,
                "second-operation-seen",
                &mut relay,
                "the same outstanding operation was not replayed on node A",
            )
            .await?;

            let response = next_text(&mut native, &mut relay).await?;
            assert_eq!(response["id"], "fixture-turn-request");
            assert_eq!(response["result"]["fixture"], "executed-once");
            let mut replayed = execute_frames(root)?;
            assert_eq!(replayed.len(), 2);
            assert_eq!(replayed[0]["data"]["message"], request);
            uuid::Uuid::parse_str(
                replayed[0]["data"]["operation"]
                    .as_str()
                    .ok_or("fixture operation UUID is missing")?,
            )?;
            let original_marker = replayed[0]["data"]
                .as_object_mut()
                .ok_or("original execution data is missing")?
                .remove("replay");
            assert!(matches!(original_marker, None | Some(Value::Bool(false))));
            let retry_marker = replayed[1]["data"]
                .as_object_mut()
                .ok_or("resubmitted execution data is missing")?
                .remove("replay");
            assert_eq!(retry_marker, Some(Value::Bool(true)));
            assert_eq!(
                replayed[0], replayed[1],
                "automatic replay must preserve the rest of the original frame",
            );
            assert_eq!(std::fs::read_to_string(root.join("effect-count"))?, "1\n");

            let selected = route.current()?;
            assert!(!route.held());
            assert_eq!(selected.identity.hostname.as_deref(), Some("node-a"));
            assert!(!Arc::ptr_eq(&selected, &remote));
            assert_eq!(remote.ssh.health(), crate::ssh::SshHealth::Healthy);
            let shared_hello: remote_codex_protocol::Hello =
                serde_json::from_value(remote.call(Request::Hello).await?)?;
            assert_eq!(shared_hello.hostname.as_deref(), Some("node-b"));

            let all_calls = calls(root)?;
            let attaches: Vec<_> = all_calls
                .iter()
                .filter(|call| call.method() == Some("attach_execution"))
                .collect();
            assert_eq!(attaches.len(), 2);
            assert_eq!(attaches[0].channel(), Some(CHANNEL));
            assert_eq!(attaches[0].after(), Some(0));
            assert_eq!(attaches[1].channel(), Some(CHANNEL));
            assert_eq!(attaches[1].after(), Some(CURSOR));
            assert!(
                attaches
                    .iter()
                    .all(|call| call.profile() == Some(profile.as_str())),
                "recovery must use the original profile",
            );
            let inspections: Vec<_> = all_calls
                .iter()
                .filter(|call| call.method() == Some("inspect_execution"))
                .collect();
            assert_eq!(inspections.len(), 3);
            assert!(
                inspections
                    .iter()
                    .all(|call| call.channel() == Some(CHANNEL))
            );
            assert_eq!(
                inspections
                    .iter()
                    .map(|call| call.node.as_str())
                    .collect::<Vec<_>>(),
                ["node-b", "node-b", "node-a"],
                "automatic probe and manual Retry must resolve the configured alias independently",
            );
            assert_eq!(std::fs::read_to_string(root.join("master-count"))?, "4\n");

            // The only Detach below is normal test cleanup, after all recovery
            // assertions have been made.
            stop_tx.send(true)?;
            tokio::time::timeout(Duration::from_secs(3), relay.as_mut()).await??;
            native.close(None).await?;
            selected.shutdown().await?;
            remote.shutdown().await?;
            store.close().await;
            Ok::<(), Box<dyn Error>>(())
        })
        .await?;
    Ok(())
}

#[tokio::test]
async fn replay_expired_owner_route_stays_held_without_attaching_or_opening() -> TestResult {
    let directory = tempfile::Builder::new()
        .prefix("raw-cluster-floor-")
        .tempdir()?;
    let root = directory.path();
    let program = root.join("fake-ssh");
    test_executable(&program, &fixture_ssh_script(VERSION))?;
    std::fs::write(root.join("next-node"), "node-a\n")?;
    std::fs::write(root.join("replay-floor"), "40\n")?;

    let store = LocalStore::open(&root.join("client-state")).await?;
    let endpoint = SshEndpoint::parse("fixture.cluster-alias", None)?;
    let server = store
        .save_connection(&endpoint, Some("cluster-fixture"))
        .await?;
    let access = ServerAccess {
        service_executable: Some("/fixture/remote-codex-server".into()),
        service_root: Some("/fixture/service-data".into()),
        ..Default::default()
    };
    let recovery = Recovery::new(store.clone(), server.id.clone());
    let options = ConnectOptions {
        config: Some("/dev/null".into()),
        batch: true,
        ..Default::default()
    };

    TEST_SSH
        .scope(program, async {
            let ssh = Arc::new(SshTransport::connect_with(options, &endpoint).await?);
            let remote =
                Arc::new(Remote::attach_shared(&store, server.clone(), access, ssh, false).await?);
            remote
                .call(Request::OpenExecution {
                    channel: CHANNEL.into(),
                    runtime: ExecutionRuntime::Installed {
                        path: "/fixture/codex".into(),
                    },
                    revision: 1,
                    mcp: Vec::new(),
                })
                .await?;
            let route = ExecutionRoute::new(remote.clone());

            std::fs::write(root.join("next-node"), "node-b\n")?;
            std::fs::write(root.join("drop-master-1"), [])?;
            wait_for_path(root, "stopped-master-1").await?;

            let mut inspect: RelayFuture<'_> = Box::pin(route.inspect(CHANNEL, CURSOR, &recovery));
            wait_for_action_required(&recovery, &mut inspect, "EXECUTION_ON_OTHER_NODE").await?;
            assert!(route.held());

            std::fs::write(root.join("next-node"), "node-a\n")?;
            assert!(futures_util::poll!(&mut inspect).is_pending());
            recovery.retry();
            wait_for_action_required(&recovery, &mut inspect, "EXECUTION_REPLAY_EXPIRED").await?;
            assert!(route.held());
            assert!(futures_util::poll!(&mut inspect).is_pending());

            let all_calls = calls(root)?;
            assert_eq!(
                all_calls
                    .iter()
                    .filter(|call| call.method() == Some("open_execution"))
                    .count(),
                1,
                "an expired replay window must not create a replacement execution",
            );
            assert!(
                all_calls
                    .iter()
                    .all(|call| call.method() != Some("attach_execution")),
                "an expired cursor must never attach",
            );
            assert!(
                all_calls
                    .iter()
                    .all(|call| call.method() != Some("detach_execution")),
            );
            assert!(execute_frames(root)?.is_empty());
            let inspections: Vec<_> = all_calls
                .iter()
                .filter(|call| call.method() == Some("inspect_execution"))
                .collect();
            assert_eq!(
                inspections
                    .iter()
                    .map(|call| call.node.as_str())
                    .collect::<Vec<_>>(),
                ["node-b", "node-b", "node-a"],
            );
            assert!(
                inspections
                    .iter()
                    .all(|call| call.channel() == Some(CHANNEL))
            );

            drop(inspect);
            remote.shutdown().await?;
            store.close().await;
            Ok::<(), Box<dyn Error>>(())
        })
        .await?;
    Ok(())
}

mod fixture;
use fixture::{
    calls, execute_frames, next_text, wait_for_action_required, wait_for_path,
    wait_for_path_while_running,
};

fn fixture_ssh_script(version: u32) -> String {
    include_str!("cluster_ssh_fixture.sh").replace("__PROTOCOL_VERSION__", &version.to_string())
}
