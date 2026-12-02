use super::{SyncSession, receipt, rollout, same_metadata};
use crate::Result;
use remote_codex_core::session::Session;
use remote_codex_protocol::{Request, SyncedSessionManifest};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionSyncState {
    LocalOnly,
    Synced,
    RemoteNewer,
    NotImported,
    Diverged,
}

#[derive(Debug, Serialize)]
pub struct SessionSyncEntry {
    pub session_id: String,
    pub local: Option<Session>,
    pub manifest: Option<SyncedSessionManifest>,
    pub state: SessionSyncState,
}

impl SyncSession<'_> {
    pub(crate) async fn list(&self, workspace: Option<&str>) -> Result<Vec<SessionSyncEntry>> {
        let remote: Vec<SyncedSessionManifest> = self
            .call(Request::ListSyncedSessions {
                sync_dir: self.dir.clone(),
                workspace: workspace.map(str::to_owned),
            })
            .await?;
        let mut entries: BTreeMap<_, _> = remote
            .into_iter()
            .map(|manifest| (manifest.session_id.clone(), (None, Some(manifest))))
            .collect();
        for archived in [false, true] {
            for entry in self
                .store
                .cached_sessions(Some(&self.remote.server.id), archived)
                .await?
            {
                if entry.remote_identity == self.remote.identity.identity
                    && workspace.is_none_or(|path| path == entry.session.cwd)
                {
                    let binding = self.store.session_binding(&entry.session.id).await?;
                    if Path::new(&binding.codex_home) == self.home {
                        let id = entry.session.id.clone();
                        entries.entry(id).or_default().0 = Some(entry.session);
                    }
                }
            }
        }
        let home = self.home.clone();
        let receipts: BTreeMap<_, _> = entries
            .keys()
            .map(|id| (id.clone(), self.receipt(id)))
            .collect();
        tokio::task::spawn_blocking(move || {
            let mut rows = Vec::new();
            let ids: HashSet<&str> = entries.keys().map(String::as_str).collect();
            let paths = rollout::find_many(&home, &ids)?;
            for (id, (local, manifest)) in entries {
                let path = paths.get(&id);
                let local = local.filter(|_| path.is_some());
                let state = match (path, &manifest) {
                    (Some(path), Some(remote)) => {
                        let snapshot = rollout::LocalSnapshot::read(path.clone())?;
                        let receipt = receipt::load(&receipts[&id])?;
                        compare(local.as_ref(), &snapshot, remote, receipt.as_ref())
                    }
                    (Some(_), None) => SessionSyncState::LocalOnly,
                    (None, Some(_)) => SessionSyncState::NotImported,
                    (None, None) => continue,
                };
                rows.push(SessionSyncEntry {
                    session_id: id,
                    local,
                    manifest,
                    state,
                });
            }
            rows.sort_by_key(|row| {
                std::cmp::Reverse(
                    row.local
                        .as_ref()
                        .map(|s| s.updated_at)
                        .or_else(|| row.manifest.as_ref().map(|m| m.updated_at)),
                )
            });
            Ok(rows)
        })
        .await
        .map_err(std::io::Error::other)?
    }
}

pub(super) fn compare(
    local: Option<&Session>,
    snapshot: &rollout::LocalSnapshot,
    remote: &SyncedSessionManifest,
    receipt: Option<&receipt::Receipt>,
) -> SessionSyncState {
    if snapshot.matches_manifest(remote) {
        match local {
            None => return SessionSyncState::NotImported,
            Some(session) if same_metadata(session, remote) => return SessionSyncState::Synced,
            Some(_) => {}
        }
    }
    if receipt.is_some_and(|seen| seen.matches(remote)) {
        SessionSyncState::LocalOnly
    } else if receipt.is_some_and(|seen| seen.matches_local(local, &snapshot.sha256, remote)) {
        SessionSyncState::RemoteNewer
    } else {
        SessionSyncState::Diverged
    }
}
