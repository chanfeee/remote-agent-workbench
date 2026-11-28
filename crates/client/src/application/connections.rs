use super::State;
use crate::{
    ClientError, Result,
    remote::{Remote, recovery},
    servers::start,
    store::{ConnectionRecord, LocalStore},
};
use remote_codex_protocol::Hello;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Default)]
pub(crate) struct ConnectionPool {
    closed: AtomicBool,
    slots: Mutex<HashMap<String, Arc<ConnectionSlot>>>,
}

#[derive(Default)]
struct ConnectionSlot {
    closing: AtomicBool,
    remote: tokio::sync::Mutex<Option<Arc<Remote>>>,
}

impl ConnectionPool {
    fn slot(&self, server_id: &str) -> Result<Arc<ConnectionSlot>> {
        if self.closed.load(Ordering::Acquire) {
            return Err(ClientError::Argument("application client is closed"));
        }
        let mut slots = self.lock_slots();
        if self.closed.load(Ordering::Acquire) {
            return Err(ClientError::Argument("application client is closed"));
        }
        Ok(slots
            .entry(server_id.into())
            .or_insert_with(|| Arc::new(ConnectionSlot::default()))
            .clone())
    }

    pub(super) async fn cache_connection(&self, remote: Arc<Remote>) -> Result<()> {
        let slot = match self.slot(&remote.server.id) {
            Ok(slot) => slot,
            Err(error) => {
                remote.shutdown().await?;
                return Err(error);
            }
        };
        let mut cached = slot.remote.lock().await;
        if self.closed.load(Ordering::Acquire) || slot.closing.load(Ordering::Acquire) {
            drop(cached);
            remote.shutdown().await?;
            return Err(ClientError::Argument("application client is closed"));
        }
        *cached = Some(remote);
        Ok(())
    }

    pub(super) fn cached_healthy(&self, server_id: &str) -> Option<Arc<Remote>> {
        let slot = self.lock_slots().get(server_id).cloned()?;
        let cached = slot.remote.try_lock().ok()?;
        if self.closed.load(Ordering::Acquire) || slot.closing.load(Ordering::Acquire) {
            return None;
        }
        cached
            .as_ref()
            .filter(|remote| remote.ssh.healthy())
            .cloned()
    }

    pub(crate) async fn synchronize_after_config_change(
        &self,
        store: &LocalStore,
        server: ConnectionRecord,
        ssh_config: Option<std::path::PathBuf>,
        use_saved_passwords: bool,
    ) {
        let Ok(slot) = self.slot(&server.id) else {
            return;
        };
        let cached = slot.remote.lock().await;
        if self.closed.load(Ordering::Acquire) || slot.closing.load(Ordering::Acquire) {
            return;
        }
        if let Some(remote) = cached.as_ref() {
            let _ = remote.synchronize(store).await;
        } else if let Ok(remote) =
            Remote::connect_running(store, server, ssh_config, true, use_saved_passwords).await
        {
            let _ = remote.synchronize(store).await;
            let _ = remote.close().await;
        }
    }

    pub(crate) async fn synchronize_cached(
        &self,
        server_id: &str,
        store: &LocalStore,
    ) -> Result<bool> {
        if self.closed.load(Ordering::Acquire) {
            return Ok(false);
        }
        let slot = self
            .lock_slots()
            .get(server_id)
            .filter(|slot| !slot.closing.load(Ordering::Acquire))
            .cloned();
        let Some(slot) = slot else {
            return Ok(false);
        };
        let cached = slot.remote.lock().await;
        if self.closed.load(Ordering::Acquire) || slot.closing.load(Ordering::Acquire) {
            return Ok(false);
        }
        let Some(remote) = cached.as_ref().filter(|remote| remote.ssh.healthy()) else {
            return Ok(false);
        };
        remote.synchronize(store).await?;
        Ok(true)
    }

    pub(super) async fn rename_cached(&self, server_id: &str, next_name: &str) {
        let slot = self.lock_slots().get(server_id).cloned();
        let Some(slot) = slot else { return };
        let mut cached = slot.remote.lock().await;
        if !slot.closing.load(Ordering::Acquire)
            && let Some(remote) = cached
                .as_ref()
                .filter(|remote| remote.server.name != next_name)
        {
            *cached = Some(Arc::new(remote.renamed(next_name)));
        }
    }

    pub(crate) async fn evict_connection(&self, server_id: &str) -> Result<()> {
        let slot = {
            let mut slots = self.lock_slots();
            let slot = slots.remove(server_id);
            if let Some(slot) = &slot {
                slot.closing.store(true, Ordering::Release);
            }
            slot
        };
        if let Some(slot) = slot {
            close_slot(slot).await?;
        }
        Ok(())
    }

    pub(crate) async fn close_connections(&self) {
        self.closed.store(true, Ordering::Release);
        let slots = {
            let mut slots = self.lock_slots();
            let slots = std::mem::take(&mut *slots);
            for slot in slots.values() {
                slot.closing.store(true, Ordering::Release);
            }
            slots
        };
        for slot in slots.into_values() {
            let _ = close_slot(slot).await;
        }
    }

    fn lock_slots(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<ConnectionSlot>>> {
        self.slots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

async fn close_slot(slot: Arc<ConnectionSlot>) -> Result<()> {
    slot.closing.store(true, Ordering::Release);
    if let Some(remote) = slot.remote.lock().await.take() {
        remote.shutdown().await?;
    }
    Ok(())
}

// Remove the cached handle while letting active holders keep their connection.
fn take_exclusive<T>(cached: &mut Option<Arc<T>>) -> Option<T> {
    cached.take().and_then(Arc::into_inner)
}

impl State {
    pub(super) async fn close_connections(&self) {
        self.connections.close_connections().await;
    }

    pub(super) async fn cache_connection(&self, remote: Remote) -> Result<()> {
        if let Err(error) = self.ensure_open() {
            remote.shutdown().await?;
            return Err(error);
        }
        self.connections.cache_connection(Arc::new(remote)).await
    }

    pub(super) async fn connect(&self, record: ConnectionRecord) -> Result<Arc<Remote>> {
        Ok(self.connect_with_hello(record, true).await?.0)
    }

    pub(super) async fn connect_with_hello(
        &self,
        record: ConnectionRecord,
        synchronize_cached: bool,
    ) -> Result<(Arc<Remote>, Hello)> {
        self.ensure_open()?;
        let server_id = record.id.clone();
        let slot = self.connections.slot(&server_id)?;
        let mut cached = slot.remote.lock().await;
        self.ensure_open()?;
        if self.connections.closed.load(Ordering::Acquire) || slot.closing.load(Ordering::Acquire) {
            return Err(ClientError::Argument("application client is closed"));
        }
        let recovered = crate::ssh::interaction::scope(
            self.options.authentication.clone(),
            recover_cached(&self.store, &mut cached),
        )
        .await?;
        if let Some((remote, hello)) = recovered {
            if synchronize_cached {
                remote.synchronize(&self.store).await?;
            }
            self.ensure_open()?;
            if self.connections.closed.load(Ordering::Acquire)
                || slot.closing.load(Ordering::Acquire)
            {
                return Err(ClientError::Argument("connection was closed"));
            }
            return Ok((remote, hello));
        }
        if let Some(remote) = take_exclusive(&mut cached)
            && Arc::strong_count(&remote.ssh) == 1
        {
            remote.shutdown().await?;
        }
        let remote = crate::ssh::interaction::scope(
            self.options.authentication.clone(),
            crate::servers::ensure(
                &self.store,
                record,
                self.options.ssh_config.clone(),
                self.options.interactive,
                !self.options.disable_saved_ssh_passwords,
                true,
                self.bundle(),
                |event| self.progress(event),
            ),
        )
        .await?;
        self.progress(crate::progress::PrepareEvent::Stage(
            crate::progress::PrepareStage::Synchronize,
        ));
        remote.synchronize(&self.store).await?;
        let remote = Arc::new(remote);
        if self.ensure_open().is_err()
            || self.connections.closed.load(Ordering::Acquire)
            || slot.closing.load(Ordering::Acquire)
        {
            drop(cached);
            remote.shutdown().await?;
            return Err(ClientError::Argument("application client is closed"));
        }
        let connection = replace_cached(&mut cached, remote);
        self.cleanup_credentials().await;
        Ok(connection)
    }
}

async fn recover_cached(
    store: &LocalStore,
    cached: &mut Option<Arc<Remote>>,
) -> Result<Option<(Arc<Remote>, Hello)>> {
    let Some(remote) = cached.as_ref() else {
        return Ok(None);
    };
    let Ok(hello) = remote.recover(false).await else {
        return Ok(None);
    };
    if !remote.deferred_upgrade() {
        return Ok(Some((remote.clone(), hello)));
    }
    match remote.retry_deferred_upgrade(store).await {
        Ok(None) => Ok(Some((remote.clone(), hello))),
        Ok(Some(upgraded)) => Ok(Some(replace_cached(cached, Arc::new(upgraded)))),
        Err(start::Error::MissingExecutable(_)) => Ok(None),
        Err(start::Error::Other(error)) if recovery::transient(&error) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn replace_cached(cached: &mut Option<Arc<Remote>>, remote: Arc<Remote>) -> (Arc<Remote>, Hello) {
    let hello = remote.identity.clone();
    *cached = Some(remote.clone());
    (remote, hello)
}

#[cfg(test)]
mod tests {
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
        let service = root.join("service");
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
            printf '%s\n' '{{"status":"waiting","details":{{"channels":1,"jobs":0}}}}'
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
                original.mark_deferred_upgrade();
                state.connections.cache_connection(original.clone()).await?;

                let (waiting, hello) = state.connect_with_hello(record.clone(), false).await?;
                assert!(Arc::ptr_eq(&waiting, &original));
                assert_eq!(hello.build_id, "old");
                assert!(root.join("waiting").is_file());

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
                    state.connect_with_hello(updated.clone(), false),
                    state.connect_with_hello(updated.clone(), false),
                );
                let (upgraded, hello) = a?;
                assert!(Arc::ptr_eq(&upgraded, &b?.0));
                assert!(Arc::ptr_eq(&upgraded.ssh, &ssh));
                assert_eq!(upgraded.server.name, "after-rename");
                assert!(!upgraded.deferred_upgrade());
                assert_eq!(hello.build_id, "new");
                assert!(hello.capabilities.iter().any(|value| value == "new"));
                assert_eq!(fs::read_to_string(root.join("ssh-starts"))?, "master\n");

                let slot = state.connections.slot(&record.id)?;
                fs::write(root.join("pause"), [])?;
                let (open, (eviction, release)) =
                    tokio::time::timeout(Duration::from_secs(5), async {
                        tokio::join!(state.connect_with_hello(updated, false), async {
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
}
