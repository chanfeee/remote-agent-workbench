use super::{Client, Session};
use crate::{
    Result,
    local::codex_home,
    remote::Remote,
    session_sync::{SyncSession, require_capability, sync_dir},
};
use std::sync::Arc;

pub use crate::session_sync::{SessionSyncEntry, SessionSyncState, SyncPullConflict};
pub use remote_codex_protocol::SyncedSessionManifest;

pub struct SessionSyncService {
    pub(super) client: Client,
}

impl SessionSyncService {
    async fn target(&self, server: &str) -> Result<(Arc<Remote>, Option<String>)> {
        let state = &self.client.0;
        let record = state.store.find_connection(server).await?;
        let dir = sync_dir(&state.store.config_snapshot(&record.id).await?.effective)?;
        let remote = state.connect(record).await?;
        require_capability(&remote.identity.capabilities)?;
        Ok((remote, dir))
    }

    pub async fn list(
        &self,
        server: &str,
        workspace: Option<&str>,
    ) -> Result<Vec<SessionSyncEntry>> {
        let (remote, dir) = self.target(server).await?;
        self.session(&remote, dir)?.list(workspace).await
    }

    pub async fn push(&self, server: &str, session_id: &str) -> Result<SyncedSessionManifest> {
        let (remote, dir) = self.target(server).await?;
        self.session(&remote, dir)?.push(session_id).await
    }

    pub async fn pull(
        &self,
        server: &str,
        session_id: &str,
        conflict: Option<SyncPullConflict>,
        expected_revision: Option<u64>,
    ) -> Result<Session> {
        let (remote, dir) = self.target(server).await?;
        self.session(&remote, dir)?
            .pull(session_id, conflict, expected_revision)
            .await
    }

    fn session<'a>(&'a self, remote: &'a Remote, dir: Option<String>) -> Result<SyncSession<'a>> {
        Ok(SyncSession {
            store: &self.client.0.store,
            remote,
            home: codex_home()?,
            dir,
        })
    }
}
