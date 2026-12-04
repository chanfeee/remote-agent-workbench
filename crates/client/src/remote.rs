pub(crate) mod bridge;
pub(crate) mod channel;
pub(crate) mod configuration;
pub(crate) mod recovery;

use crate::{
    ClientError, Result,
    servers::start,
    ssh::{ConnectOptions, SshTransport},
    store::{ConfigSnapshot, ConnectionRecord, LocalStore, ServerAccess},
};
pub(crate) use channel::Channel;
use remote_codex_protocol::{Hello, Request, ServiceActivity};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

pub(crate) struct Remote {
    pub(crate) ssh: Arc<SshTransport>,
    pub(crate) server: ConnectionRecord,
    pub(crate) access: ServerAccess,
    pub(crate) identity: Hello,
    pub(crate) profile: String,
    reconnect: Arc<tokio::sync::Mutex<()>>,
    deferred_upgrade: Arc<Mutex<Option<DeferredUpgrade>>>,
}

#[derive(Clone, Copy)]
struct DeferredUpgrade {
    activity: Option<ServiceActivity>,
}

impl Remote {
    /// Inspect or configure a running compatible supervisor without replacing
    /// it, so server checks remain available during pending updates.
    pub(crate) async fn connect_running(
        store: &LocalStore,
        server: ConnectionRecord,
        config: Option<PathBuf>,
        batch: bool,
        use_saved_passwords: bool,
    ) -> Result<Self> {
        let access = store.server_access(&server.id).await?;
        let ssh = SshTransport::connect_with(
            ConnectOptions {
                interaction: crate::ssh::interaction::current(),
                config: config.or_else(|| access.ssh_config.clone()),
                batch,
                credentials: use_saved_passwords
                    .then(|| crate::ssh::credentials::Credentials::saved(store, &server.id)),
                ..Default::default()
            }
            .for_server(store, &server.id)
            .await?,
            &server.endpoint,
        )
        .await?;
        Self::attach(store, server, access, ssh).await
    }

    pub(crate) async fn attach(
        store: &LocalStore,
        server: ConnectionRecord,
        access: ServerAccess,
        ssh: SshTransport,
    ) -> Result<Self> {
        Self::attach_with(store, server, access, ssh, true).await
    }

    pub(crate) async fn attach_with(
        store: &LocalStore,
        server: ConnectionRecord,
        access: ServerAccess,
        ssh: SshTransport,
        verify_identity: bool,
    ) -> Result<Self> {
        Self::attach_shared(store, server, access, Arc::new(ssh), verify_identity).await
    }

    pub(crate) async fn attach_shared(
        store: &LocalStore,
        server: ConnectionRecord,
        access: ServerAccess,
        ssh: Arc<SshTransport>,
        verify_identity: bool,
    ) -> Result<Self> {
        let profile = format!("{}/{}", store.installation_id().await?, server.id);
        let identity: Hello = {
            let mut channel = Channel::open(&ssh, &server, &access).await?;
            serde_json::from_value(channel.call(&profile, Request::Hello).await?)?
        };
        if !remote_codex_adapter::catalog::compatible_service(
            identity.protocol,
            &identity.capabilities,
        ) {
            return Err(ClientError::RemoteFault("SERVICE_UPDATE_REQUIRED".into(),
                "running service is incompatible; finish active work and reconnect to apply the prepared update".into(), false));
        }
        if verify_identity
            && access
                .remote_identity
                .as_ref()
                .is_some_and(|old| old != &identity.identity)
        {
            return Err(ClientError::RemoteFault("REMOTE_IDENTITY_CHANGED".into(), "remote installation identity changed; verify the server before using saved sessions".into(), false));
        }
        Ok(Self::new(ssh, server, access, identity, profile))
    }

    /// Probe the saved SSH target over an independent transport for a route to
    /// an existing execution. This deliberately does not prepare or configure
    /// the remote service and does not replace the shared connection.
    pub(crate) async fn fresh_execution_route(&self, interactive: bool) -> Result<Self> {
        let ssh = Arc::new(
            self.ssh
                .fresh_connection(&self.server.endpoint, interactive)
                .await?,
        );
        let mut candidate = Self::new(
            ssh,
            self.server.clone(),
            self.access.clone(),
            self.identity.clone(),
            self.profile.clone(),
        );
        let identity = async {
            let response = candidate.call(Request::Hello).await?;
            let identity: Hello = serde_json::from_value(response)?;
            candidate.verify_recovery_hello(identity)
        }
        .await;
        match identity {
            Ok(identity) => {
                candidate.identity = identity;
                Ok(candidate)
            }
            Err(error) => {
                let _ = candidate.shutdown().await;
                Err(error)
            }
        }
    }

    pub(super) fn new(
        ssh: Arc<SshTransport>,
        server: ConnectionRecord,
        access: ServerAccess,
        identity: Hello,
        profile: String,
    ) -> Self {
        Self {
            ssh,
            server,
            access,
            identity,
            profile,
            reconnect: Arc::default(),
            deferred_upgrade: Arc::default(),
        }
    }

    pub(crate) fn renamed(&self, name: &str) -> Self {
        let mut server = self.server.clone();
        server.name = name.into();
        Self {
            ssh: self.ssh.clone(),
            server,
            access: self.access.clone(),
            identity: self.identity.clone(),
            profile: self.profile.clone(),
            reconnect: self.reconnect.clone(),
            deferred_upgrade: self.deferred_upgrade.clone(),
        }
    }

    pub(crate) fn refreshed(&self, hello: Hello) -> Self {
        Self {
            reconnect: self.reconnect.clone(),
            ..Self::new(
                self.ssh.clone(),
                self.server.clone(),
                self.access.clone(),
                hello,
                self.profile.clone(),
            )
        }
    }

    pub(crate) fn mark_deferred_upgrade(&self, activity: Option<ServiceActivity>) {
        let mut deferred = self
            .deferred_upgrade
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if deferred.is_none() || activity.is_some() {
            *deferred = Some(DeferredUpgrade { activity });
        }
    }

    pub(crate) fn deferred_upgrade(&self) -> bool {
        self.deferred_upgrade
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }

    pub(crate) fn deferred_activity(&self) -> Option<ServiceActivity> {
        self.deferred_upgrade
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .and_then(|deferred| deferred.activity)
    }

    pub(crate) async fn retry_deferred_upgrade(
        &self,
        store: &LocalStore,
        expected_build: Option<&str>,
    ) -> std::result::Result<Option<Self>, start::Error> {
        let _guard = self.reconnect.lock().await;
        if !self.deferred_upgrade() {
            return Ok(None);
        }
        if let Some(activity) = self.ensure_service().await? {
            self.mark_deferred_upgrade(Some(activity));
            return Ok(None);
        }
        let mut access = self.access.clone();
        access.remote_identity = Some(self.identity.identity.clone());
        let mut upgraded =
            Self::attach_shared(store, self.server.clone(), access, self.ssh.clone(), true).await?;
        if let Some(expected) = expected_build.filter(|expected| !expected.is_empty())
            && upgraded.identity.build_id != expected
        {
            return Err(ClientError::RemoteFault(
                "SERVICE_BUILD_MISMATCH".into(),
                "a different service build started during update".into(),
                false,
            )
            .into());
        }
        // Older handles still carry their original capabilities. Let them refresh
        // after this upgrade while serializing subsequent attempts on the same SSH connection.
        upgraded.reconnect = self.reconnect.clone();
        Ok(Some(upgraded))
    }

    async fn ensure_service(&self) -> std::result::Result<Option<ServiceActivity>, start::Error> {
        start::ensure(
            &self.ssh,
            &self.server.endpoint,
            self.access
                .service_executable
                .as_deref()
                .ok_or(ClientError::RemoteResponse)?,
            self.access
                .service_root
                .as_deref()
                .ok_or(ClientError::RemoteResponse)?,
        )
        .await
    }

    pub(crate) async fn channel(&self) -> Result<Channel> {
        let mut channel = Channel::open(&self.ssh, &self.server, &self.access).await?;
        channel.expected_identity = Some(self.identity.identity.clone());
        Ok(channel)
    }

    pub(crate) async fn recover(&self, interactive: bool) -> Result<Hello> {
        self.recover_with(interactive, false).await
    }

    pub(crate) async fn recover_silent(&self) -> Result<Hello> {
        self.recover_with(false, true).await
    }

    async fn recover_with(&self, interactive: bool, silent: bool) -> Result<Hello> {
        let _guard = self.reconnect.lock().await;
        if silent {
            self.ssh
                .ensure_connected_silent(&self.server.endpoint)
                .await?;
        } else {
            self.ssh
                .ensure_connected(&self.server.endpoint, interactive)
                .await?;
        }
        // A healthy supervisor is never replaced as a side effect of reconnect.
        let response = match self.call(Request::Hello).await {
            Ok(value) => value,
            Err(error) if recovery::transient(&error) => {
                if let Some(activity) = self.ensure_service().await? {
                    self.mark_deferred_upgrade(Some(activity));
                }
                self.call(Request::Hello).await?
            }
            Err(error) => return Err(error),
        };
        let hello: Hello = serde_json::from_value(response)?;
        self.verify_recovery_hello(hello)
    }

    fn verify_recovery_hello(&self, hello: Hello) -> Result<Hello> {
        if hello.identity != self.identity.identity {
            return Err(remote_codex_protocol::Fault::new(
                "REMOTE_IDENTITY_CHANGED",
                "remote installation identity changed; verify the server before restoring work",
            )
            .into());
        }
        if !remote_codex_adapter::catalog::compatible_service(hello.protocol, &hello.capabilities) {
            return Err(remote_codex_protocol::Fault::new(
                "SERVICE_UPDATE_REQUIRED",
                "running execution service does not support safe recovery",
            )
            .into());
        }
        Ok(hello)
    }

    pub(crate) async fn probe(&self) -> Result<Hello> {
        self.verify_recovery_hello(serde_json::from_value(self.call(Request::Hello).await?)?)
    }

    pub(crate) async fn bind_identity(&self, store: &LocalStore) -> Result<()> {
        if self.access.remote_identity.is_some() {
            return Ok(());
        }
        store
            .bind_remote_identity(
                &self.server,
                &self.identity.identity,
                self.access
                    .service_root
                    .as_deref()
                    .ok_or(ClientError::RemoteResponse)?,
            )
            .await
    }

    pub(crate) async fn call(&self, request: Request) -> Result<serde_json::Value> {
        let mut channel = self.channel().await?;
        tokio::time::timeout(
            Duration::from_secs(40),
            channel.call(&self.profile, request),
        )
        .await
        .map_err(|_| ClientError::Timeout)?
    }

    pub(crate) async fn synchronize(&self, store: &LocalStore) -> Result<ConfigSnapshot> {
        self.synchronize_checked(store, |_| Ok(())).await
    }

    pub(crate) async fn synchronize_checked(
        &self,
        store: &LocalStore,
        check: impl Fn(&ConfigSnapshot) -> Result<()>,
    ) -> Result<ConfigSnapshot> {
        configuration::synchronize(|| configuration::sync_once(self, store, &check)).await
    }

    pub(crate) async fn reconcile_config(
        &self,
        store: &LocalStore,
    ) -> std::result::Result<i64, configuration::ConfigureFailure> {
        let check = |_: &ConfigSnapshot| Ok(());
        let snapshot =
            configuration::reconcile(|| configuration::sync_once(self, store, &check)).await?;
        Ok(snapshot.revision.saved)
    }

    pub(crate) async fn close(self) -> Result<()> {
        match Arc::try_unwrap(self.ssh) {
            Ok(ssh) => ssh.close().await,
            Err(ssh) => ssh.shutdown().await,
        }
    }

    pub(crate) async fn shutdown(&self) -> Result<()> {
        self.ssh.shutdown().await
    }
}
