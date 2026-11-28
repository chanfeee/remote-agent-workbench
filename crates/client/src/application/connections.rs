use super::State;
use crate::{
    ClientError, Result,
    progress::PrepareEvent,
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
            return;
        }
        let Ok(remote) = Remote::connect_running(store, server, ssh_config, true).await else {
            return;
        };
        let _ = remote.synchronize(store).await;
        let _ = remote.close().await;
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
        self.connections
            .cache_connection(Arc::new(remote))
            .await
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
        if self.connections.closed.load(Ordering::Acquire)
            || slot.closing.load(Ordering::Acquire)
        {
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
                true,
                self.bundle(),
                |event: PrepareEvent| self.progress(event),
            ),
        )
        .await?;
        self.progress(PrepareEvent::Stage(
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
    async fn replacing_a_deferred_connection_keeps_ssh_and_refreshes_hello() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = LocalStore::open(&directory.path().join("state")).await?;
        let record = store
            .save_connection(
                &crate::connection::SshEndpoint::parse("fixture.invalid", None)?,
                None,
            )
            .await?;
        let ssh = Arc::new(crate::ssh::SshTransport::test_stub()?);
        let hello = |build: &str| -> Result<Hello> {
            Ok(serde_json::from_value(serde_json::json!({
                "protocol": remote_codex_protocol::VERSION,
                "identity": "fixture-installation",
                "home": "/fixture",
                "user": "fixture",
                "version": "fixture",
                "build_id": build,
                "capabilities": [build],
            }))?)
        };
        let remote = |build| -> Result<Remote> {
            Ok(Remote::new(
                ssh.clone(),
                record.clone(),
                Default::default(),
                hello(build)?,
                "fixture".into(),
            ))
        };
        let old = Arc::new(remote("old")?);
        assert!(!old.deferred_upgrade());
        assert!(
            old.retry_deferred_upgrade(&store)
                .await
                .map_err(ClientError::from)?
                .is_none()
        );
        old.mark_deferred_upgrade();
        assert!(old.deferred_upgrade());
        let mut cached = Some(old.clone());

        let (upgraded, hello) = replace_cached(&mut cached, Arc::new(remote("new")?));

        assert!(
            cached
                .as_ref()
                .is_some_and(|remote| Arc::ptr_eq(&upgraded, remote))
        );
        assert!(Arc::ptr_eq(&old.ssh, &upgraded.ssh));
        assert_eq!(hello.build_id, "new");
        assert_eq!(hello.capabilities, ["new"]);
        assert!(!upgraded.deferred_upgrade());
        assert_eq!(old.identity.build_id, "old");
        store.close().await;
        Ok(())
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
