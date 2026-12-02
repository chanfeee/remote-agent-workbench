mod disk;
#[cfg(test)]
mod tests;

use crate::{Checked, Result};
use cap_std::fs::Dir;
use remote_codex_protocol::{
    Fault, MAX_FRAME, MAX_SYNC_ROLLOUT, Request, SYNC_CHUNK, SyncChunk, SyncedSessionManifest,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{Read, Seek, SeekFrom, Write},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const MAX_ACTIVE_UPLOADS: usize = 16;
const STAGE_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) struct SessionSync {
    uploads: Mutex<HashMap<String, Upload>>,
    upload_slots: Arc<Semaphore>,
}

struct Upload {
    owner: String,
    dir: Arc<Dir>,
    paths: disk::Paths,
    staged: disk::Stage,
    manifest: SyncedSessionManifest,
    expected: Option<u64>,
    written: u64,
    expires: Instant,
    _slot: OwnedSemaphorePermit,
}

impl Default for SessionSync {
    fn default() -> Self {
        Self {
            uploads: Mutex::default(),
            upload_slots: Arc::new(Semaphore::new(MAX_ACTIVE_UPLOADS)),
        }
    }
}

impl SessionSync {
    pub(crate) fn has_active_uploads(&self) -> Result<bool> {
        Ok(!self.uploads()?.is_empty())
    }

    pub(crate) fn dispatch(&self, owner: &str, request: &Request) -> Result<Value> {
        match request {
            Request::ListSyncedSessions {
                sync_dir,
                workspace,
            } => {
                drop(self.uploads()?);
                list(&*disk::root(sync_dir.as_deref())?, workspace.as_deref())
            }
            Request::BeginSyncPush {
                sync_dir,
                manifest,
                expected_revision,
            } => encode(self.begin(
                owner,
                sync_dir.as_deref(),
                manifest.clone(),
                *expected_revision,
            )?),
            Request::WriteSyncChunk {
                token,
                offset,
                bytes,
            } => {
                self.uploads()?
                    .get_mut(token)
                    .filter(|upload| upload.owner == owner)
                    .ok_or_else(upload_not_found)?
                    .write(*offset, bytes)?;
                Ok(json!({}))
            }
            Request::CommitSyncPush { token } => encode(self.take_upload(owner, token)?.commit()?),
            Request::CancelSyncPush { token } => {
                self.take_upload(owner, token)?;
                Ok(json!({}))
            }
            Request::ReadSyncChunk {
                sync_dir,
                session_id,
                offset,
                expected_revision,
            } => {
                drop(self.uploads()?);
                encode(read(
                    sync_dir.as_deref(),
                    session_id,
                    *offset,
                    *expected_revision,
                )?)
            }
            _ => Err(Fault::new(
                "INVALID_REQUEST",
                "expected a session sync request",
            )),
        }
    }

    fn uploads(&self) -> Result<MutexGuard<'_, HashMap<String, Upload>>> {
        let mut uploads = self
            .uploads
            .lock()
            .checked("SESSION_SYNC", "session uploads are unavailable")?;
        let now = Instant::now();
        uploads.retain(|_, upload| upload.expires > now);
        Ok(uploads)
    }

    fn begin(
        &self,
        owner: &str,
        root: Option<&str>,
        manifest: SyncedSessionManifest,
        expected: Option<u64>,
    ) -> Result<String> {
        validate(&manifest)?;
        drop(self.uploads()?);
        let slot = self
            .upload_slots
            .clone()
            .try_acquire_owned()
            .checked("SYNC_BUSY", "too many active session uploads")?;
        let paths = disk::Paths::new(&manifest.session_id)?;
        let dir = disk::root(root)?;
        {
            let _lock = paths.lock(&dir)?;
            disk::reconcile(&dir, &paths)?;
            check_revision(paths.manifest(&dir)?.as_ref(), expected)?;
            disk::regular_file(&dir, &paths.rollout)?;
        }
        let staged = disk::Stage::new(dir.clone())?;
        let token = uuid::Uuid::new_v4().to_string();
        self.uploads()?.insert(
            token.clone(),
            Upload {
                owner: owner.into(),
                dir,
                paths,
                staged,
                manifest,
                expected,
                written: 0,
                expires: Instant::now() + STAGE_TIMEOUT,
                _slot: slot,
            },
        );
        Ok(token)
    }

    fn take_upload(&self, owner: &str, token: &str) -> Result<Upload> {
        let mut uploads = self.uploads()?;
        if uploads
            .get(token)
            .is_some_and(|upload| upload.owner == owner)
        {
            return uploads.remove(token).ok_or_else(upload_not_found);
        }
        Err(upload_not_found())
    }
}

fn upload_not_found() -> Fault {
    Fault::new(
        "SYNC_UPLOAD_NOT_FOUND",
        "session upload is unavailable or expired",
    )
}

impl Upload {
    fn write(&mut self, offset: u64, bytes: &[u8]) -> Result<()> {
        if offset != self.written
            || bytes.is_empty()
            || bytes.len() > SYNC_CHUNK
            || self.written + bytes.len() as u64 > self.manifest.rollout_bytes
        {
            return Err(Fault::new(
                "SYNC_INVALID_CHUNK",
                "session upload chunk is out of sequence or exceeds the rollout length",
            ));
        }
        self.staged
            .file
            .write_all(bytes)
            .checked("SYNC_IO", "cannot stage rollout chunk")?;
        self.written += bytes.len() as u64;
        self.expires = Instant::now() + STAGE_TIMEOUT;
        Ok(())
    }

    fn commit(mut self) -> Result<SyncedSessionManifest> {
        let _lock = self.paths.lock(&self.dir)?;
        disk::reconcile(&self.dir, &self.paths)?;
        self.staged
            .file
            .sync_all()
            .checked("SYNC_IO", "cannot flush staged rollout")?;
        disk::verify(&mut self.staged.file, &self.manifest)?;
        let current = self.paths.manifest(&self.dir)?;
        check_revision(current.as_ref(), self.expected)?;
        if disk::regular_file(&self.dir, &self.paths.rollout)?.is_some() != current.is_some() {
            return Err(disk::integrity());
        }
        self.manifest.revision = self
            .expected
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(conflict)?;
        self.manifest.synced_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .checked("SYNC_IO", "server clock precedes the Unix epoch")?
            .as_secs() as i64;
        let json = manifest_bytes(&self.manifest)?;
        disk::publish(
            &self.dir,
            &self.paths,
            self.staged,
            &json,
            current.is_some(),
        )?;
        Ok(self.manifest)
    }
}

fn list(dir: &Dir, workspace: Option<&str>) -> Result<Value> {
    let mut manifests = Vec::new();
    let mut size = 32;
    for entry in dir
        .entries()
        .checked("SYNC_IO", "cannot list synced sessions")?
    {
        let name = entry
            .checked("SYNC_IO", "cannot inspect synced session directory")?
            .file_name();
        let Some(id) = name
            .to_str()
            .and_then(|name| name.strip_suffix(".manifest.json"))
        else {
            continue;
        };
        let paths = disk::Paths::new(id)?;
        if let Some(manifest) = paths.manifest(dir)?
            && workspace.is_none_or(|workspace| workspace == manifest.cwd)
        {
            disk::regular_file(dir, &paths.rollout)?;
            size += manifest_bytes(&manifest)?.len() + 1;
            if size > MAX_FRAME {
                return Err(Fault::new(
                    "SYNC_LIST_TOO_LARGE",
                    "too many synced sessions for one response; select a workspace",
                ));
            }
            manifests.push(manifest);
        }
    }
    manifests.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    encode(manifests)
}

fn read(root: Option<&str>, id: &str, offset: u64, expected: Option<u64>) -> Result<SyncChunk> {
    let paths = disk::Paths::new(id)?;
    let dir = disk::root(root)?;
    let _lock = paths.lock(&dir)?;
    disk::reconcile(&dir, &paths)?;
    let manifest = paths.manifest(&dir)?;
    if expected.is_some() {
        check_revision(manifest.as_ref(), expected)?;
    }
    let manifest = manifest.ok_or_else(|| Fault::new("SYNC_NOT_FOUND", "session is not synced"))?;
    validate(&manifest)?;
    if offset > manifest.rollout_bytes {
        return Err(Fault::new(
            "SYNC_INVALID_CHUNK",
            "invalid synced session read offset",
        ));
    }
    let mut file = disk::regular_file(&dir, &paths.rollout)?.ok_or_else(disk::integrity)?;
    if offset == 0 {
        disk::verify(&mut file, &manifest)?;
    }
    if file
        .metadata()
        .checked("SYNC_IO", "cannot inspect synced rollout")?
        .len()
        != manifest.rollout_bytes
    {
        return Err(disk::integrity());
    }
    let mut bytes = vec![0; (manifest.rollout_bytes - offset).min(SYNC_CHUNK as u64) as usize];
    file.seek(SeekFrom::Start(offset))
        .and_then(|_| file.read_exact(&mut bytes))
        .checked("SYNC_IO", "cannot read synced rollout chunk")?;
    Ok(SyncChunk { manifest, bytes })
}

fn validate(manifest: &SyncedSessionManifest) -> Result<()> {
    if manifest.rollout_bytes == 0 || manifest.rollout_bytes > MAX_SYNC_ROLLOUT {
        return Err(Fault::new(
            "SYNC_ROLLOUT_SIZE",
            "synced rollout must contain at most 64 MiB",
        ));
    }
    if manifest.rollout_sha256.len() != 64
        || !manifest
            .rollout_sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || !remote_codex_core::path::within(&manifest.cwd, "/")
    {
        return Err(Fault::new(
            "SYNC_INVALID_MANIFEST",
            "invalid synced session workspace or SHA-256",
        ));
    }
    manifest_bytes(manifest)?;
    Ok(())
}

fn manifest_bytes(manifest: &SyncedSessionManifest) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(manifest).checked(
        "SYNC_INVALID_MANIFEST",
        "cannot encode synced session manifest",
    )?;
    if bytes.len() as u64 > disk::MAX_MANIFEST {
        return Err(Fault::new(
            "SYNC_INVALID_MANIFEST",
            "synced session manifest exceeds 16 KiB",
        ));
    }
    Ok(bytes)
}

fn check_revision(current: Option<&SyncedSessionManifest>, expected: Option<u64>) -> Result<()> {
    if current.map(|manifest| manifest.revision) == expected {
        Ok(())
    } else {
        Err(conflict())
    }
}

fn conflict() -> Fault {
    Fault::new(
        "SYNC_REVISION_CONFLICT",
        "synced session revision changed; reload before retrying",
    )
}

fn encode(value: impl serde::Serialize) -> Result<Value> {
    serde_json::to_value(value).checked("SYNC_IO", "cannot encode session sync response")
}
