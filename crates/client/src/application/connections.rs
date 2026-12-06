use super::{
    FileServerBinding, State,
    configuration_sync::{ConfigSync, ConfigSyncWaiter},
};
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
    time::Duration,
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
    config_sync: ConfigSync,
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

    pub(crate) fn cached_healthy(&self, server_id: &str) -> Option<Arc<Remote>> {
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

    pub(crate) async fn replace_if_same(&self, previous: &Remote, replacement: Arc<Remote>) {
        let slot = self.lock_slots().get(&previous.server.id).cloned();
        let Some(slot) = slot else { return };
        let mut cached = slot.remote.lock().await;
        if !self.closed.load(Ordering::Acquire)
            && !slot.closing.load(Ordering::Acquire)
            && let Some(existing) = cached.as_ref()
            && Arc::ptr_eq(&existing.ssh, &previous.ssh)
            && existing.identity.identity == previous.identity.identity
            && existing.identity.build_id == previous.identity.build_id
        {
            *cached = Some(if existing.server.name == replacement.server.name {
                replacement
            } else {
                Arc::new(replacement.renamed(&existing.server.name))
            });
        }
    }

    pub(super) fn synchronize_after_config_change(
        &self,
        store: &LocalStore,
        server: ConnectionRecord,
        revision: i64,
        explicit: bool,
        ssh_config: Option<std::path::PathBuf>,
        use_saved_passwords: bool,
    ) -> Result<Option<ConfigSyncWaiter>> {
        let slot = self.slot(&server.id)?;
        let store = store.clone();
        let remote = self
            .cached_healthy(&server.id)
            .filter(|remote| remote.server.endpoint == server.endpoint);
        let mut sync = slot.config_sync.lock();
        if self.closed.load(Ordering::Acquire) || slot.closing.load(Ordering::Acquire) {
            return Err(ClientError::Argument("application client is closed"));
        }
        Ok(sync.start(&slot.config_sync, revision, explicit, move || {
            let (store, remote, server, ssh_config) = (
                store.clone(),
                remote.clone(),
                server.clone(),
                ssh_config.clone(),
            );
            async move {
                if let Some(remote) = &remote {
                    return remote.reconcile_config(&store).await;
                }
                let remote = tokio::time::timeout(
                    Duration::from_secs(10),
                    Remote::connect_running(&store, server, ssh_config, true, use_saved_passwords),
                )
                .await
                .map_err(|_| ClientError::Timeout)??;
                let result = remote.reconcile_config(&store).await;
                let _ = remote.close().await;
                result
            }
        }))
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
    let task = slot.config_sync.lock().cancel();
    if let Some(task) = task {
        let _ = task.await;
    }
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
        Ok(self.connect_with_hello(record).await?.0)
    }

    pub(super) async fn connect_with_hello(
        &self,
        record: ConnectionRecord,
    ) -> Result<(Arc<Remote>, Hello)> {
        self.connect_with_file_binding(record, None).await
    }

    pub(super) async fn connect_with_file_binding(
        &self,
        record: ConnectionRecord,
        binding: Option<&FileServerBinding>,
    ) -> Result<(Arc<Remote>, Hello)> {
        self.ensure_open()?;
        let server_id = record.id.clone();
        let slot = self.connections.slot(&server_id)?;
        let mut cached = slot.remote.lock().await;
        self.ensure_open()?;
        if self.connections.closed.load(Ordering::Acquire) || slot.closing.load(Ordering::Acquire) {
            return Err(ClientError::Argument("application client is closed"));
        }
        if let (Some(binding), Some(remote)) = (binding, cached.as_ref()) {
            binding.check_remote(remote)?;
        }
        let bundle = self.bundle_for(&record.id);
        let recovered = crate::ssh::interaction::scope(
            self.options.authentication.clone(),
            recover_cached(&self.store, &mut cached, bundle.sha256),
        )
        .await?;
        if let Some((remote, hello)) = recovered {
            if let Some(binding) = binding {
                binding.check_remote(&remote)?;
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
                bundle,
                |event| self.progress(event),
            ),
        )
        .await?;
        if let Some(binding) = binding
            && let Err(error) = binding.check_remote(&remote)
        {
            let _ = remote.shutdown().await;
            return Err(error);
        }
        remote.bind_identity(&self.store).await?;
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
    expected_build: &str,
) -> Result<Option<(Arc<Remote>, Hello)>> {
    let Some(mut remote) = cached.clone() else {
        return Ok(None);
    };
    if !expected_build.is_empty()
        && !start::matches_bundle(remote.access.service_executable.as_deref(), expected_build)
    {
        return Ok(None);
    }
    if !remote
        .ssh
        .matches_server_transport(store, &remote.server.id)
        .await?
    {
        return Ok(None);
    }
    let Ok(hello) = remote.recover(false).await else {
        return Ok(None);
    };
    let current_build = !expected_build.is_empty() && hello.build_id == expected_build;
    if hello.build_id != remote.identity.build_id {
        let refreshed = remote.refreshed(hello.clone());
        if !current_build && remote.deferred_upgrade() {
            refreshed.mark_deferred_upgrade(remote.deferred_activity());
        }
        remote = Arc::new(refreshed);
        *cached = Some(remote.clone());
    }
    if current_build {
        return Ok(Some((remote, hello)));
    }
    if !expected_build.is_empty() {
        remote.mark_deferred_upgrade(None);
    }
    if !remote.deferred_upgrade() {
        return Ok(Some((remote, hello)));
    }
    match remote
        .retry_deferred_upgrade(store, Some(expected_build))
        .await
    {
        Ok(None) => Ok(Some((remote, hello))),
        Ok(Some(upgraded)) => Ok(Some(replace_cached(cached, Arc::new(upgraded)))),
        Err(start::Error::MissingExecutable(_)) => Ok(None),
        Err(start::Error::Other(error)) if error.code() == "SERVICE_UPDATE_BUSY" => {
            Ok(Some((remote, hello)))
        }
        Err(start::Error::Other(error))
            if error.code() == "SERVICE_BUILD_MISMATCH" || recovery::transient(&error) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

fn replace_cached(cached: &mut Option<Arc<Remote>>, remote: Arc<Remote>) -> (Arc<Remote>, Hello) {
    let hello = remote.identity.clone();
    *cached = Some(remote.clone());
    (remote, hello)
}

#[cfg(test)]
mod tests;
