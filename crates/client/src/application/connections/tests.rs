use super::*;

#[cfg(unix)]
#[tokio::test]
async fn deferred_upgrade_reuses_ssh_during_concurrent_opens() -> Result<()> {
    use crate::ssh::{ConnectOptions, SshTransport, TEST_SSH, test_executable};
    use std::{fs, time::Duration};

    let directory = tempfile::tempdir()?;
    let root = directory.path();
    let client = super::super::Client::open(super::super::ClientOptions {
        data_dir: Some(root.join("store")),
        service: super::super::ServiceBundle::embedded(b"fixture bundle", "new".into()),
        ..Default::default()
    })
    .await?;
    let state = &client.0;
    let record = state
        .store
        .save_connection(
            &crate::connection::SshEndpoint::parse("fixture.invalid", None)?,
            Some("before-rename"),
        )
        .await?;

    let program = root.join("fake-ssh");
    test_executable(
        &program,
        r#"#!/bin/sh
set -eu
while test "$1" != --; do
    case "$1" in
        -S) socket=$2; shift ;;
        -M) master=1 ;;
    esac
    shift
done
shift 2
if test "${master:-0}" = 1; then
    printf 'master\n' >> "${0%/*}/ssh-starts"
    : > "$socket"
    exec /bin/sleep 60
fi
test -f "$socket"
case "$1" in
    'sh -s'|'exec '*' relay') exec /bin/sh -c "$1" ;;
    *) exit 1 ;;
esac
"#,
    )?;
    let service = root.join("new/remote-codex-server");
    fs::create_dir(root.join("new"))?;
    test_executable(
        &service,
        &format!(
            r#"#!/bin/sh
set -eu
test "$1" = --state
case "$3" in
    ensure)
        if test -f "$2/waiting"; then
            : > "$2/ready"
            printf '%s\n' '{{"status":"ready"}}'
        else
            : > "$2/waiting"
            printf '%s\n' '{{"status":"waiting","details":{{"channels":1,"jobs":2,"transfers":3}}}}'
        fi ;;
    relay)
        IFS= read -r request
        case "$request" in *'"method":"hello"'*) ;; *) exit 1 ;; esac
        if test -f "$2/pause"; then
            : > "$2/entered"
            while ! test -f "$2/release"; do /bin/sleep 0.01; done
        fi
        build=old
        if test -f "$2/ready"; then build=new; fi
        printf '{{"type":"result","data":{{"protocol":{},"identity":"fixture-installation","home":"/fixture","user":"fixture","version":"fixture","build_id":"%s","capabilities":["command-approval-v1","session-permissions-v1","execution-recovery-v1","%s"]}}}}\n' "$build" "$build" ;;
esac
"#,
            remote_codex_protocol::VERSION
        ),
    )?;
    let access = crate::store::ServerAccess {
        service_executable: Some(service.to_string_lossy().into_owned()),
        service_root: Some(root.to_string_lossy().into_owned()),
        ..Default::default()
    };

    TEST_SSH
        .scope(program, async {
            let ssh = Arc::new(
                SshTransport::connect_with(
                    ConnectOptions {
                        batch: true,
                        ..Default::default()
                    },
                    &record.endpoint,
                )
                .await?,
            );
            let original = Arc::new(
                Remote::attach_shared(&state.store, record.clone(), access, ssh.clone(), true)
                    .await?,
            );
            state.connections.cache_connection(original.clone()).await?;

            let (waiting, hello) = state.connect_with_hello(record.clone()).await?;
            assert!(Arc::ptr_eq(&waiting, &original));
            assert_eq!(hello.build_id, "old");
            assert!(root.join("waiting").is_file());
            let activity = waiting
                .deferred_activity()
                .ok_or(ClientError::RemoteResponse)?;
            assert_eq!(
                (activity.channels, activity.jobs, activity.transfers),
                (1, 2, 3)
            );

            client
                .servers()
                .update(&record.name, "after-rename", record.endpoint.host(), None)
                .await?;
            let renamed = state
                .connections
                .cached_healthy(&record.id)
                .ok_or(ClientError::RemoteResponse)?;
            assert_eq!(renamed.server.name, "after-rename");
            assert!(Arc::ptr_eq(&renamed.ssh, &ssh));
            assert!(renamed.deferred_upgrade());
            let updated = state.store.find_connection("after-rename").await?;
            let (a, b) = tokio::join!(
                state.connect_with_hello(updated.clone()),
                state.connect_with_hello(updated.clone()),
            );
            let (upgraded, hello) = a?;
            assert!(Arc::ptr_eq(&upgraded, &b?.0));
            assert!(Arc::ptr_eq(&upgraded.ssh, &ssh));
            assert_eq!(upgraded.server.name, "after-rename");
            assert!(!upgraded.deferred_upgrade());
            assert_eq!(hello.build_id, "new");
            assert!(hello.capabilities.iter().any(|value| value == "new"));
            assert_eq!(fs::read_to_string(root.join("ssh-starts"))?, "master\n");

            assert!(matches!(
                renamed.retry_deferred_upgrade(&state.store, Some("unexpected")).await,
                Err(start::Error::Other(error)) if error.code() == "SERVICE_BUILD_MISMATCH"
            ));
            state
                .connections
                .replace_if_same(&renamed, renamed.clone())
                .await;
            assert!(
                state
                    .connections
                    .cached_healthy(&record.id)
                    .is_some_and(|cached| Arc::ptr_eq(&cached, &upgraded))
            );
            state.connections.cache_connection(renamed.clone()).await?;
            let replacement = original
                .retry_deferred_upgrade(&state.store, Some("new"))
                .await?
                .ok_or(ClientError::RemoteResponse)?;
            let replacement = Arc::new(replacement);
            state
                .connections
                .replace_if_same(&original, replacement.clone())
                .await;
            let cached = state
                .connections
                .cached_healthy(&record.id)
                .ok_or(ClientError::RemoteResponse)?;
            assert_eq!(cached.identity.build_id, "new");
            assert_eq!(cached.server.name, "after-rename");

            // A cached snapshot can also discover a replacement on reconnect.
            state.connections.cache_connection(renamed.clone()).await?;
            let (refreshed, hello) = state.connect_with_hello(updated.clone()).await?;
            assert!(!Arc::ptr_eq(&refreshed, &renamed));
            assert!(Arc::ptr_eq(&refreshed.ssh, &ssh));
            assert_eq!(hello.build_id, "new");
            assert_eq!(refreshed.identity.build_id, "new");
            assert!(!refreshed.deferred_upgrade());

            let slot = state.connections.slot(&record.id)?;
            fs::write(root.join("pause"), [])?;
            let (open, (eviction, release)) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(state.connect_with_hello(updated), async {
                    while !root.join("entered").exists() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    tokio::join!(state.connections.evict_connection(&record.id), async {
                        while !slot.closing.load(Ordering::Acquire) {
                            tokio::task::yield_now().await;
                        }
                        fs::write(root.join("release"), [])
                    })
                })
            })
            .await
            .map_err(|_| ClientError::Timeout)?;
            release?;
            eviction?;
            assert!(matches!(
                open,
                Err(ClientError::Argument("connection was closed"))
            ));
            state
                .connections
                .replace_if_same(&refreshed, replacement)
                .await;
            assert!(state.connections.cached_healthy(&record.id).is_none());
            client.close().await;
            Ok(())
        })
        .await
}

#[test]
fn discarding_a_failed_cache_entry_only_returns_exclusive_connections() {
    let active = Arc::new("shared connection");
    let mut cached = Some(active.clone());
    assert_eq!(take_exclusive(&mut cached), None);
    assert!(cached.is_none());
    assert_eq!(Arc::strong_count(&active), 1);

    cached = Some(active);
    assert_eq!(take_exclusive(&mut cached), Some("shared connection"));
    assert!(cached.is_none());
}

#[tokio::test]
async fn connection_slots_are_reused_until_eviction_or_shutdown() -> Result<()> {
    let pool = ConnectionPool::default();
    let first = pool.slot("first")?;
    let second = pool.slot("second")?;
    assert!(Arc::ptr_eq(&first, &pool.slot("first")?));
    assert!(!Arc::ptr_eq(&first, &second));

    pool.evict_connection("first").await?;
    assert!(first.closing.load(Ordering::Acquire));
    assert!(!Arc::ptr_eq(&first, &pool.slot("first")?));
    assert!(Arc::ptr_eq(&second, &pool.slot("second")?));

    pool.close_connections().await;
    assert!(pool.slots.lock().is_ok_and(|map| map.is_empty()));
    assert!(pool.slot("second").is_err());
    Ok(())
}
