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
                        let matches_remote = rollout::matches_manifest(path, remote)?;
                        let receipt = receipt::load(&receipts[&id])?;
                        let matches_seen_rollout = match &receipt {
                            Some(seen) => rollout::matches_sha256(path, seen.sha256())?,
                            None => false,
                        };
                        if matches_remote && local.is_none() {
                            SessionSyncState::NotImported
                        } else {
                            classify(
                                matches_remote
                                    && local
                                        .as_ref()
                                        .is_some_and(|session| same_metadata(session, remote)),
                                receipt.as_ref().is_some_and(|seen| seen.matches(remote)),
                                matches_seen_rollout,
                            )
                        }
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

pub(super) fn classify(
    matches_remote: bool,
    receipt_matches_remote: bool,
    local_matches_receipt: bool,
) -> SessionSyncState {
    if matches_remote {
        SessionSyncState::Synced
    } else if receipt_matches_remote {
        SessionSyncState::LocalOnly
    } else if local_matches_receipt {
        SessionSyncState::RemoteNewer
    } else {
        SessionSyncState::Diverged
    }
}
