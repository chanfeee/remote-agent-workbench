mod catalog;
mod import;
mod receipt;
mod rollout;
#[cfg(test)]
mod tests;

use crate::{
    ClientError, Result,
    config::{ConfigKey, ConfigValue, EffectiveConfig},
    local::lease::Lease,
    remote::Remote,
    store::LocalStore,
    workspace_lock::WorkspaceLock,
};
pub use catalog::{SessionSyncEntry, SessionSyncState};
use import::{binding, install};
use remote_codex_core::session::Session;
use remote_codex_protocol::{
    Fault, MAX_SYNC_ROLLOUT, Request, SESSION_SYNC_CAPABILITY, SYNC_CHUNK, SyncChunk,
    SyncedSessionManifest, valid_sync_session_id,
};
use rollout::{ImportPolicy, LocalSnapshot};
use serde::{Deserialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncWriteExt},
};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncPullConflict {
    #[default]
    Reject,
    KeepLocalBackup,
    Replace,
}

pub(crate) fn sync_dir(config: &EffectiveConfig) -> Result<Option<String>> {
    if config.get(&ConfigKey::SessionSyncEnabled) != Some(&ConfigValue::Boolean(true)) {
        return Err(Fault::new(
            "SESSION_SYNC_DISABLED",
            "enable session sync in this server's settings first",
        )
        .into());
    }
    match config.get(&ConfigKey::SessionSyncDir) {
        Some(ConfigValue::Text(path)) => Ok((path != "auto").then(|| path.clone())),
        _ => Err(ClientError::RemoteResponse),
    }
}

pub(crate) fn require_capability(capabilities: &[String]) -> Result<()> {
    if !capabilities
        .iter()
        .any(|capability| capability == SESSION_SYNC_CAPABILITY)
    {
        return Err(Fault::new(
            "SERVICE_UPDATE_REQUIRED",
            "update the remote service to use session sync",
        )
        .into());
    }
    Ok(())
}

pub(crate) struct SyncSession<'a> {
    pub store: &'a LocalStore,
    pub remote: &'a Remote,
    pub home: PathBuf,
    pub dir: Option<String>,
}

impl SyncSession<'_> {
    async fn call<T: DeserializeOwned>(&self, request: Request) -> Result<T> {
        require_capability(&self.remote.identity.capabilities)?;
        Ok(serde_json::from_value(self.remote.call(request).await?)?)
    }

    async fn read(
        &self,
        id: &str,
        offset: u64,
        expected_revision: Option<u64>,
    ) -> Result<SyncChunk> {
        let chunk: SyncChunk = self
            .call(Request::ReadSyncChunk {
                sync_dir: self.dir.clone(),
                session_id: id.into(),
                offset,
                expected_revision,
            })
            .await?;
        validate_revision(&chunk.manifest, expected_revision)?;
        Ok(chunk)
    }

    fn receipt(&self, id: &str) -> PathBuf {
        receipt::path(
            &self.store.directory,
            &self.remote.server.id,
            self.dir.as_deref(),
            &self.home,
            id,
        )
    }

    pub(crate) async fn push(&self, id: &str) -> Result<SyncedSessionManifest> {
        validate_id(id)?;
        let _lease = Lease::acquire(&self.store.directory, id, false).await?;
        let binding = self.store.session_binding(id).await?;
        if binding.server_id != self.remote.server.id
            || binding.remote_identity != self.remote.identity.identity
            || Path::new(&binding.codex_home) != self.home
        {
            return Err(ClientError::Argument(
                "session is not bound to this server and local Codex home",
            ));
        }
        let home = self.home.clone();
        let thread = id.to_owned();
        let (file, size, sha256) = tokio::task::spawn_blocking(move || {
            let path = rollout::find(&home, &thread)?.ok_or(ClientError::Argument(
                "session has no local rollout to push",
            ))?;
            rollout::open_upload(&path, &thread)
        })
        .await
        .map_err(std::io::Error::other)??;
        let manifest = SyncedSessionManifest {
            session_id: id.into(),
            title: binding.session.title.clone(),
            cwd: binding.session.cwd.clone(),
            created_at: binding.session.created_at,
            updated_at: binding.session.updated_at,
            archived: binding.session.archived,
            execution_mode: binding.execution_mode,
            codex_version: binding.codex_version,
            revision: 0,
            rollout_sha256: sha256,
            rollout_bytes: size,
            source_installation: self.store.installation_id().await?,
            synced_at: 0,
        };
        let receipt_path = self.receipt(id);
        let seen = receipt::load(&receipt_path)?;
        let current = match self.read(id, 0, None).await {
            Ok(chunk) => Some(chunk.manifest),
            Err(error) if error.code() == "SYNC_NOT_FOUND" => None,
            Err(error) => return Err(error),
        };
        if let Some(current) = &current {
            if current.rollout_sha256 == manifest.rollout_sha256
                && current.rollout_bytes == manifest.rollout_bytes
                && same_metadata(&binding.session, current)
            {
                receipt::save(&receipt_path, current)?;
                return Ok(current.clone());
            }
            if seen.as_ref().is_none_or(|seen| !seen.matches(current)) {
                return Err(Fault::new(
                    "SYNC_REVISION_CONFLICT",
                    "pull the latest synced revision before replacing it",
                )
                .into());
            }
        }
        let token: String = self
            .call(Request::BeginSyncPush {
                sync_dir: self.dir.clone(),
                manifest,
                expected_revision: current.as_ref().map(|m| m.revision),
            })
            .await?;
        if let Err(error) = self.upload_chunks(File::from_std(file), size, &token).await {
            let _ = self
                .call::<serde::de::IgnoredAny>(Request::CancelSyncPush { token })
                .await;
            return Err(error);
        }
        let committed: SyncedSessionManifest = self.call(Request::CommitSyncPush { token }).await?;
        receipt::save(&receipt_path, &committed)?;
        Ok(committed)
    }

    async fn upload_chunks(&self, mut file: File, size: u64, token: &str) -> Result<()> {
        let mut offset = 0;
        while offset < size {
            let mut bytes = vec![0; (size - offset).min(SYNC_CHUNK as u64) as usize];
            file.read_exact(&mut bytes).await?;
            let count = bytes.len() as u64;
            self.call::<serde::de::IgnoredAny>(Request::WriteSyncChunk {
                token: token.into(),
                offset,
                bytes,
            })
            .await?;
            offset += count;
        }
        Ok(())
    }

    pub(crate) async fn pull(
        &self,
        id: &str,
        conflict: Option<SyncPullConflict>,
        expected_revision: Option<u64>,
    ) -> Result<Session> {
        validate_id(id)?;
        let _lease = Lease::acquire(&self.store.directory, id, false).await?;
        let local = match self.store.session_binding(id).await {
            Ok(binding) if binding.server_id != self.remote.server.id => {
                return Err(ClientError::Argument(
                    "session is already bound to another server",
                ));
            }
            Ok(binding)
                if binding.remote_identity == self.remote.identity.identity
                    && Path::new(&binding.codex_home) == self.home =>
            {
                Some(binding.session)
            }
            Ok(_) | Err(ClientError::NotFound) => None,
            Err(error) => return Err(error),
        };
        let chunk = self.read(id, 0, expected_revision).await?;
        let manifest = chunk.manifest.clone();
        if manifest.session_id != id
            || manifest.rollout_bytes == 0
            || manifest.rollout_bytes > MAX_SYNC_ROLLOUT
            || !remote_codex_core::path::within(&manifest.cwd, "/")
        {
            return Err(ClientError::RemoteResponse);
        }
        let _workspace = WorkspaceLock::acquire(
            &self.store.directory,
            &self.remote.server.id,
            Some(&manifest.cwd),
            false,
        )?;
        let receipt_path = self.receipt(id);
        let home = self.home.clone();
        let thread = id.to_owned();
        let policy = match conflict.unwrap_or_default() {
            SyncPullConflict::Replace => ImportPolicy::Replace,
            conflict => {
                let local_receipt = receipt_path.clone();
                let (snapshot, seen) = tokio::task::spawn_blocking(move || {
                    Ok::<_, ClientError>((
                        rollout::snapshot(&home, &thread)?,
                        receipt::load(&local_receipt)?,
                    ))
                })
                .await
                .map_err(std::io::Error::other)??;
                import_policy(
                    local.as_ref(),
                    snapshot,
                    &manifest,
                    seen.as_ref(),
                    conflict,
                    &self.store.directory,
                )?
            }
        };
        let staged = self.download(&manifest, chunk).await?;
        let config = self.store.config_snapshot(&self.remote.server.id).await?;
        if sync_dir(&config.effective)? != self.dir {
            return Err(ClientError::RevisionConflict);
        }
        let binding = binding(
            &self.home,
            &self.remote.server.id,
            &self.remote.identity.identity,
            &config,
            &manifest,
        )?;
        let home = self.home.clone();
        let store = self.store.clone();
        // Once publication starts, finish rebinding even if the caller closes.
        tokio::spawn(async move {
            let (_lease, _workspace) = (_lease, _workspace);
            install(
                &store,
                home,
                binding,
                manifest,
                staged,
                &receipt_path,
                policy,
            )
            .await
        })
        .await
        .map_err(std::io::Error::other)?
    }

    async fn download(
        &self,
        manifest: &SyncedSessionManifest,
        mut chunk: SyncChunk,
    ) -> Result<rollout::StagedRollout> {
        let file = tempfile::NamedTempFile::new_in(&self.home)?;
        let mut output = File::from_std(file.reopen()?);
        let mut hash = Sha256::new();
        let mut offset = 0;
        loop {
            let remaining = manifest.rollout_bytes - offset;
            if &chunk.manifest != manifest
                || chunk.bytes.len() as u64 != remaining.min(SYNC_CHUNK as u64)
            {
                return Err(ClientError::RemoteResponse);
            }
            output.write_all(&chunk.bytes).await?;
            hash.update(&chunk.bytes);
            offset += chunk.bytes.len() as u64;
            if offset == manifest.rollout_bytes {
                break;
            }
            chunk = self
                .read(&manifest.session_id, offset, Some(manifest.revision))
                .await?;
        }
        output.flush().await?;
        Ok(rollout::StagedRollout {
            file,
            sha256: format!("{:x}", hash.finalize()),
        })
    }
}

fn import_policy(
    local: Option<&Session>,
    snapshot: Option<LocalSnapshot>,
    manifest: &SyncedSessionManifest,
    seen: Option<&receipt::Receipt>,
    conflict: SyncPullConflict,
    store_directory: &Path,
) -> Result<ImportPolicy> {
    let unpublished = snapshot.as_ref().is_some_and(|snapshot| {
        matches!(
            catalog::compare(local, snapshot, manifest, seen),
            SessionSyncState::LocalOnly | SessionSyncState::Diverged
        )
    });
    match conflict {
        SyncPullConflict::Reject if unpublished => Err(local_conflict()),
        SyncPullConflict::Reject => Ok(ImportPolicy::Reject(snapshot)),
        SyncPullConflict::KeepLocalBackup => Ok(ImportPolicy::KeepLocalBackup {
            expected: snapshot,
            directory: store_directory.to_owned(),
            local: local.cloned(),
            unpublished,
        }),
        SyncPullConflict::Replace => Ok(ImportPolicy::Replace),
    }
}

fn local_conflict() -> ClientError {
    Fault::new(
        "SYNC_LOCAL_CONFLICT",
        "local session has unpublished changes; keep a local backup or explicitly replace it",
    )
    .into()
}

fn validate_revision(manifest: &SyncedSessionManifest, expected: Option<u64>) -> Result<()> {
    if expected.is_some_and(|expected| manifest.revision != expected) {
        return Err(Fault::new(
            "SYNC_REVISION_CONFLICT",
            "synced session revision changed; reload before retrying",
        )
        .into());
    }
    Ok(())
}

fn validate_id(id: &str) -> Result<()> {
    if valid_sync_session_id(id) {
        Ok(())
    } else {
        Err(ClientError::Argument("invalid session id"))
    }
}

fn same_metadata(session: &Session, manifest: &SyncedSessionManifest) -> bool {
    session.title == manifest.title
        && session.cwd == manifest.cwd
        && session.archived == manifest.archived
        && session.updated_at == manifest.updated_at
        && session.created_at == manifest.created_at
}
