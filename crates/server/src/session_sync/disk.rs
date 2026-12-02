use crate::{
    Checked, Result,
    files::io::{open_dir_nofollow, open_file_nofollow},
};
use cap_std::fs::{Dir, DirBuilder, DirBuilderExt, File, MetadataExt, OpenOptions, OpenOptionsExt};
use remote_codex_protocol::{
    Fault, MAX_SYNC_ROLLOUT, SyncedSessionManifest, valid_sync_session_id,
};
use rustix::{
    fs::{FlockOperation, Mode, OFlags, flock, openat},
    io::Errno,
};
use sha2::{Digest, Sha256};
use std::time::{Duration, SystemTime};
use std::{
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    sync::Arc,
};

pub(super) const MAX_MANIFEST: u64 = 16 * 1024;
#[path = "lock.rs"]
mod lock;
// Upload tokens expire after two minutes; leave a wide margin for old staged files.
const STALE_STAGE_AGE: Duration = Duration::from_secs(10 * 60);

pub(super) fn root(explicit: Option<&str>) -> Result<Arc<Dir>> {
    let invalid = || {
        Fault::new(
            "SYNC_INVALID_PATH",
            "session sync requires a private absolute directory without symlinks",
        )
    };
    let path = match explicit {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(std::env::var_os("HOME").ok_or_else(invalid)?)
            .join(".remote-codex/synced-sessions"),
    };
    let text = path.to_str().ok_or_else(invalid)?;
    if !remote_codex_core::path::within(text, "/")
        || text.split('/').any(|part| part == ".")
        || path == Path::new("/")
    {
        return Err(invalid());
    }
    let mut dir = Dir::open_ambient_dir("/", cap_std::ambient_authority())
        .checked("SYNC_INVALID_PATH", "cannot open filesystem root")?;
    let mut builder = DirBuilder::new();
    builder.mode(0o700);
    for component in path.components() {
        let Component::Normal(name) = component else {
            continue;
        };
        dir = match open_dir_nofollow(&dir, name) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                match dir.create_dir_with(name, &builder) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(_) => return Err(invalid()),
                }
                open_dir_nofollow(&dir, name).map_err(|_| invalid())?
            }
            entry => entry.map_err(|_| invalid())?,
        };
    }
    let metadata = dir.dir_metadata().map_err(|_| invalid())?;
    if metadata.uid() != nix::unistd::geteuid().as_raw() || metadata.mode() & 0o777 != 0o700 {
        return Err(invalid());
    }
    Ok(Arc::new(dir))
}

pub(super) struct Paths {
    pub manifest: String,
    pub rollout: String,
    backup: String,
    lock: String,
}

impl Paths {
    pub(super) fn new(id: &str) -> Result<Self> {
        if !valid_sync_session_id(id) {
            return Err(Fault::new("SYNC_INVALID_ID", "invalid session id"));
        }
        Ok(Self {
            manifest: format!("{id}.manifest.json"),
            rollout: format!("{id}.rollout.jsonl"),
            backup: format!(".{id}.rollout.jsonl.previous"),
            lock: format!(".{id}.sync.lock"),
        })
    }

    pub(super) fn manifest(&self, dir: &Dir) -> Result<Option<SyncedSessionManifest>> {
        let Some(file) = regular_file(dir, &self.manifest)? else {
            return Ok(None);
        };
        let mut json = Vec::new();
        file.take(MAX_MANIFEST + 1)
            .read_to_end(&mut json)
            .checked("SYNC_IO", "cannot read synced session manifest")?;
        let manifest: SyncedSessionManifest = serde_json::from_slice(&json).checked(
            "SYNC_INVALID_MANIFEST",
            "cannot decode synced session manifest",
        )?;
        if json.len() as u64 > MAX_MANIFEST
            || Self::new(&manifest.session_id)?.manifest != self.manifest
        {
            return Err(Fault::new(
                "SYNC_INVALID_MANIFEST",
                "invalid stored session manifest",
            ));
        }
        Ok(Some(manifest))
    }

    pub(super) fn lock<'a>(&self, dir: &'a Dir) -> Result<SessionLock<'a>> {
        let invalid = || Fault::new("SYNC_INVALID_PATH", "invalid sync lock path");
        let fd = match openat(
            dir,
            self.lock.as_str(),
            OFlags::CREATE | OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::RUSR | Mode::WUSR,
        ) {
            Err(Errno::LOOP | Errno::ISDIR) => return Err(invalid()),
            entry => entry.checked("SYNC_IO", "cannot open sync lock")?,
        };
        let file = File::from_std(fd.into());
        if !file
            .metadata()
            .checked("SYNC_IO", "cannot inspect sync lock")?
            .is_file()
        {
            return Err(invalid());
        }
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(SessionLock::File { file }),
            Err(Errno::NOSYS | Errno::OPNOTSUPP | Errno::NOLCK) => self.lock_directory(dir),
            Err(error) if io::Error::from(error).kind() == io::ErrorKind::WouldBlock => {
                Err(sync_busy())
            }
            Err(_) => Err(Fault::new("SYNC_IO", "cannot reserve synced session")),
        }
    }

    pub(super) fn lock_directory<'a>(&self, dir: &'a Dir) -> Result<SessionLock<'a>> {
        lock::lock_directory(dir, &self.lock)
    }
}

pub(super) enum SessionLock<'a> {
    File { file: File },
    Directory { dir: &'a Dir, path: String },
}

impl Drop for SessionLock<'_> {
    fn drop(&mut self) {
        match self {
            Self::File { file } => {
                // A concurrently spawned child can briefly inherit the descriptor before exec.
                let _ = flock(file, FlockOperation::Unlock);
            }
            Self::Directory { dir, path } => {
                let _ = dir.remove_file(format!("{path}/owner.json"));
                let _ = dir.remove_dir(path);
            }
        }
    }
}

fn sync_busy() -> Fault {
    Fault::new(
        "SYNC_BUSY",
        "session sync is publishing or reading this session; retry shortly",
    )
}

pub(super) fn regular_file(dir: &Dir, name: &str) -> Result<Option<File>> {
    match open_file_nofollow(dir, name.as_ref()) {
        Ok(file)
            if file
                .metadata()
                .checked("SYNC_IO", "cannot inspect synced file")?
                .is_file() =>
        {
            Ok(Some(file))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        _ => Err(Fault::new(
            "SYNC_INVALID_PATH",
            "synced files must be regular files without symlinks",
        )),
    }
}

pub(super) struct Stage {
    dir: Arc<Dir>,
    name: String,
    pub file: File,
}

impl Stage {
    pub(super) fn new(dir: Arc<Dir>) -> Result<Self> {
        let name = format!(".sync-{}.tmp", uuid::Uuid::new_v4());
        let file = dir
            .open_with(
                &name,
                OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .mode(0o600),
            )
            .checked("SYNC_IO", "cannot stage synced session")?;
        Ok(Self { dir, name, file })
    }

    pub(super) fn publish(&self, name: &str) -> Result<()> {
        self.dir
            .rename(&self.name, &self.dir, name)
            .checked("SYNC_IO", "cannot publish synced session file")
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = self.dir.remove_file(&self.name);
    }
}

pub(super) fn verify(file: &mut File, manifest: &SyncedSessionManifest) -> Result<()> {
    file.seek(SeekFrom::Start(0))
        .checked("SYNC_IO", "cannot seek synced rollout")?;
    let mut hash = Sha256::new();
    let len = io::copy(&mut file.take(MAX_SYNC_ROLLOUT + 1), &mut hash)
        .checked("SYNC_IO", "cannot hash synced rollout")?;
    if len > MAX_SYNC_ROLLOUT
        || len != manifest.rollout_bytes
        || format!("{:x}", hash.finalize()) != manifest.rollout_sha256
    {
        return Err(integrity());
    }
    Ok(())
}

pub(super) fn integrity() -> Fault {
    Fault::new(
        "SYNC_INTEGRITY_MISMATCH",
        "synced rollout length or SHA-256 does not match the manifest",
    )
}

// Reconcile interrupted publishes while holding the lock used for publishing.
pub(super) fn reconcile(dir: &Dir, paths: &Paths) -> Result<()> {
    cleanup_stale_stages(dir)?;
    let Some(mut backup) = regular_file(dir, &paths.backup)? else {
        let manifest = paths.manifest(dir)?;
        let rollout = regular_file(dir, &paths.rollout)?;
        if manifest.is_none() && rollout.is_some() {
            dir.remove_file(&paths.rollout)
                .checked("SYNC_IO", "cannot remove uncommitted synced rollout")?;
        }
        return Ok(());
    };
    if let Some(manifest) = paths.manifest(dir)? {
        if let Some(mut rollout) = regular_file(dir, &paths.rollout)?
            && verify(&mut rollout, &manifest).is_ok()
        {
            return dir
                .remove_file(&paths.backup)
                .checked("SYNC_IO", "cannot clean up the previous synced rollout");
        }
        if verify(&mut backup, &manifest).is_ok() {
            return dir
                .rename(&paths.backup, dir, &paths.rollout)
                .checked("SYNC_IO", "cannot restore the previous synced rollout");
        }
    }
    Err(Fault::unknown(
        "an interrupted sync publish could not be recovered from the stored manifest",
    ))
}

fn cleanup_stale_stages(dir: &Dir) -> Result<()> {
    let mut stale = Vec::new();
    for entry in dir
        .entries()
        .checked("SYNC_IO", "cannot inspect staged session files")?
    {
        let entry = entry.checked("SYNC_IO", "cannot inspect staged session files")?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let is_stage = name
            .strip_prefix(".sync-")
            .and_then(|name| name.strip_suffix(".tmp"))
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok());
        if !is_stage {
            continue;
        }
        let Some(file) = regular_file(dir, name)? else {
            continue;
        };
        let modified = file
            .metadata()
            .checked("SYNC_IO", "cannot inspect staged session file")?
            .modified()
            .map(cap_std::time::SystemTime::into_std)
            .checked("SYNC_IO", "cannot read staged session modification time")?;
        if SystemTime::now()
            .duration_since(modified)
            .is_ok_and(|age| age >= STALE_STAGE_AGE)
        {
            stale.push(name.to_owned());
        }
    }
    for name in stale {
        match dir.remove_file(name) {
            // Another session or service may have collected the same abandoned stage.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            result => {
                result.checked("SYNC_IO", "cannot remove an abandoned staged session file")?
            }
        }
    }
    Ok(())
}

pub(super) fn publish(
    dir: &Arc<Dir>,
    paths: &Paths,
    rollout: Stage,
    manifest: &[u8],
    replacing: bool,
) -> Result<()> {
    let mut metadata = Stage::new(dir.clone())?;
    metadata
        .file
        .write_all(manifest)
        .and_then(|()| metadata.file.sync_all())
        .checked("SYNC_IO", "cannot write synced session manifest")?;
    // Keep the previous rollout available for rollback until the manifest commits.
    let backup = &paths.backup;
    if replacing {
        dir.rename(&paths.rollout, dir, backup)
            .checked("SYNC_IO", "cannot reserve the previous synced rollout")?;
    }
    let mut published = false;
    let result = rollout.publish(&paths.rollout).and_then(|()| {
        published = true;
        metadata.publish(&paths.manifest)
    });
    if result.is_err() {
        let restored = if replacing {
            dir.rename(backup, dir, &paths.rollout)
        } else if published {
            dir.remove_file(&paths.rollout)
        } else {
            Ok(())
        };
        restored.map_err(|_| {
            Fault::unknown("sync publish failed and the previous rollout could not be restored")
        })?;
    } else if replacing {
        dir.remove_file(backup).map_err(|_| {
            Fault::unknown("sync published but the previous rollout could not be cleaned up")
        })?;
    }
    result
}
