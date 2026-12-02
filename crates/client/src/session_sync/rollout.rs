use super::local_conflict;
use crate::{ClientError, Result, store::private_directory};
use remote_codex_core::session::Session;
use remote_codex_protocol::{MAX_SYNC_ROLLOUT, SyncedSessionManifest, valid_sync_session_id};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek},
    path::{Path, PathBuf},
};

const MAX_HEADER: u64 = 1024 * 1024;

pub(super) fn find(home: &Path, id: &str) -> Result<Option<PathBuf>> {
    if !valid_sync_session_id(id) {
        return Err(ClientError::Argument("invalid session id"));
    }
    Ok(find_many(home, &HashSet::from([id]))?.remove(id))
}

pub(super) fn find_many(home: &Path, ids: &HashSet<&str>) -> Result<HashMap<String, PathBuf>> {
    let mut found = HashMap::new();
    if ids.is_empty() {
        return Ok(found);
    }
    for archived in [false, true] {
        let root = home.join(if archived {
            "archived_sessions"
        } else {
            "sessions"
        });
        let Some(entries) = directory(&root)? else {
            continue;
        };
        let mut stack = vec![entries];
        while let Some(entries) = stack.pop() {
            for entry in entries {
                let entry = entry?;
                let kind = entry.file_type()?;
                if !archived && kind.is_dir() {
                    stack.push(fs::read_dir(entry.path())?);
                } else if let Some(name) = entry
                    .file_name()
                    .to_str()
                    .and_then(|name| name.strip_prefix("rollout-")?.strip_suffix(".jsonl"))
                    && name
                        .rmatch_indices('-')
                        .any(|(offset, _)| ids.contains(&name[offset + 1..]))
                {
                    if !kind.is_file() {
                        return Err(ClientError::Argument("rollout must be a regular file"));
                    }
                    let path = entry.path();
                    if let Some(id) = header_id(File::open(&path)?)?
                        && ids.contains(id.as_str())
                        && name
                            .strip_suffix(&id)
                            .is_some_and(|prefix| prefix.ends_with('-'))
                        && found.insert(id, path).is_some()
                    {
                        return Err(ClientError::Argument(
                            "multiple local rollouts have this session id",
                        ));
                    }
                }
            }
        }
    }
    Ok(found)
}

fn directory(path: &Path) -> Result<Option<fs::ReadDir>> {
    match fs::symlink_metadata(path) {
        Ok(info) if info.is_dir() => Ok(Some(fs::read_dir(path)?)),
        Ok(_) => Err(ClientError::Argument(
            "Codex session directories must not be symlinks",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn matches_header(reader: impl Read, id: &str) -> Result<bool> {
    Ok(header_id(reader)?.as_deref() == Some(id))
}

fn header_id(reader: impl Read) -> Result<Option<String>> {
    let mut line = Vec::new();
    BufReader::new(reader)
        .take(MAX_HEADER + 1)
        .read_until(b'\n', &mut line)?;
    if line.ends_with(b"\n") && line.len() as u64 <= MAX_HEADER {
        Ok(remote_codex_adapter::rollout_session_id(&line)?)
    } else {
        Ok(None)
    }
}

pub(super) fn open_upload(path: &Path, id: &str) -> Result<(File, u64, String)> {
    let mut file = File::open(path)?;
    let (size, sha256) = digest((&mut file).take(MAX_SYNC_ROLLOUT + 1))?;
    if size > MAX_SYNC_ROLLOUT {
        return Err(ClientError::Argument("session rollout exceeds 64 MiB"));
    }
    file.rewind()?;
    if !matches_header(&mut file, id)? {
        return Err(ClientError::Argument(
            "rollout metadata does not match the session id",
        ));
    }
    file.rewind()?;
    Ok((file, size, sha256))
}

#[derive(PartialEq, Eq)]
pub(super) struct LocalSnapshot {
    path: PathBuf,
    len: u64,
    pub sha256: String,
}

impl LocalSnapshot {
    pub(super) fn read(path: PathBuf) -> Result<Self> {
        let (len, sha256) = digest(File::open(&path)?)?;
        Ok(Self { path, len, sha256 })
    }

    pub(super) fn matches_manifest(&self, manifest: &SyncedSessionManifest) -> bool {
        self.len == manifest.rollout_bytes
            && self.len <= MAX_SYNC_ROLLOUT
            && self.sha256 == manifest.rollout_sha256
    }
}

pub(super) fn snapshot(home: &Path, id: &str) -> Result<Option<LocalSnapshot>> {
    find(home, id)?.map(LocalSnapshot::read).transpose()
}

fn digest(mut reader: impl Read) -> Result<(u64, String)> {
    let mut hash = Sha256::new();
    let size = io::copy(&mut reader, &mut hash)?;
    Ok((size, format!("{:x}", hash.finalize())))
}

fn backup(path: &Path, store_directory: &Path, id: &str, local: Option<&Session>) -> Result<()> {
    let directory = store_directory.join("session-sync").join("backups");
    private_directory(&directory)?;
    let timestamp = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    let destination = directory.join(format!("{id}-{timestamp}.jsonl"));
    let mut backup = tempfile::NamedTempFile::new_in(&directory)?;
    io::copy(&mut File::open(path)?, backup.as_file_mut())?;
    backup.as_file().sync_all()?;
    let metadata_path = if let Some(session) = local {
        let path = destination.with_extension("meta.json");
        let file = tempfile::NamedTempFile::new_in(&directory)?;
        serde_json::to_writer(
            file.as_file(),
            &serde_json::json!({
                "session_id": session.id,
                "title": session.title,
                "cwd": session.cwd,
                "archived": session.archived,
                "updated_at": session.updated_at,
            }),
        )?;
        file.as_file().sync_all()?;
        file.persist_noclobber(&path).map_err(|error| error.error)?;
        Some(path)
    } else {
        None
    };
    if let Err(error) = backup.persist_noclobber(&destination) {
        if let Some(path) = metadata_path {
            fs::remove_file(path)?;
        }
        return Err(error.error.into());
    }
    Ok(())
}

pub(super) struct ImportRollback {
    destination: PathBuf,
    previous: Option<PathBuf>,
    backup: Option<tempfile::NamedTempFile>,
}

impl ImportRollback {
    pub(super) fn commit(self) {
        drop(self.backup);
    }

    pub(super) fn rollback(mut self) -> Result<()> {
        match (self.previous.take(), self.backup.take()) {
            (Some(previous), Some(backup)) if previous != self.destination => {
                backup
                    .persist_noclobber(&previous)
                    .map_err(|error| error.error)?;
                fs::remove_file(&self.destination)?;
            }
            (Some(previous), Some(backup)) => {
                backup.persist(&previous).map_err(|error| error.error)?;
            }
            (None, None) => fs::remove_file(&self.destination)?,
            _ => return Err(ClientError::Argument("invalid rollout rollback state")),
        }
        Ok(())
    }
}

pub(super) struct StagedRollout {
    pub file: tempfile::NamedTempFile,
    pub sha256: String,
}

pub(super) enum ImportPolicy {
    Reject(Option<LocalSnapshot>),
    KeepLocalBackup {
        expected: Option<LocalSnapshot>,
        directory: PathBuf,
        local: Option<Session>,
        unpublished: bool,
    },
    Replace,
}

pub(super) fn import(
    home: &Path,
    manifest: &SyncedSessionManifest,
    mut download: StagedRollout,
    policy: ImportPolicy,
) -> Result<ImportRollback> {
    let file = download.file.as_file_mut();
    file.rewind()?;
    if !valid_sync_session_id(&manifest.session_id)
        || manifest.rollout_bytes > MAX_SYNC_ROLLOUT
        || file.metadata()?.len() != manifest.rollout_bytes
        || download.sha256 != manifest.rollout_sha256
        || !matches_header(&mut *file, &manifest.session_id)?
    {
        return Err(ClientError::RemoteFault(
            "SYNC_INTEGRITY_MISMATCH".into(),
            "rollout size, SHA-256 or session metadata does not match".into(),
            false,
        ));
    }

    let existing = match &policy {
        ImportPolicy::Reject(expected) => expected.as_ref().map(|snapshot| snapshot.path.clone()),
        _ => find(home, &manifest.session_id)?,
    };
    let sessions = home.join("sessions");
    let destination =
        if let Some(path) = existing.as_ref().filter(|path| path.starts_with(&sessions)) {
            path.clone()
        } else {
            let time = time::OffsetDateTime::from_unix_timestamp(manifest.created_at)
                .ok()
                .filter(|time| (1..=9999).contains(&time.year()))
                .ok_or(ClientError::Argument(
                    "invalid synced session creation time",
                ))?;
            let (year, month, day) = (time.year(), time.month() as u8, time.day());
            let mut directory = home.to_owned();
            for component in [
                "sessions".into(),
                format!("{year:04}"),
                format!("{month:02}"),
                format!("{day:02}"),
            ] {
                directory.push(component);
                if self::directory(&directory)?.is_none() {
                    match fs::create_dir(&directory) {
                        Ok(()) => {}
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                            self::directory(&directory)?;
                        }
                        Err(error) => return Err(error.into()),
                    }
                }
            }
            let (hour, minute, second) = time.to_hms();
            directory.join(format!(
                "rollout-{year:04}-{month:02}-{day:02}T{hour:02}-{minute:02}-{second:02}-{}.jsonl",
                manifest.session_id
            ))
        };
    let parent = destination
        .parent()
        .ok_or(ClientError::Argument("invalid rollout destination"))?;
    let rollback = if let Some(previous) = existing.as_ref() {
        let previous_parent = previous
            .parent()
            .ok_or(ClientError::Argument("invalid existing rollout path"))?;
        let mut source = File::open(previous).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound && !matches!(policy, ImportPolicy::Replace) {
                local_conflict()
            } else {
                error.into()
            }
        })?;
        let mut backup = tempfile::NamedTempFile::new_in(previous_parent)?;
        io::copy(&mut source, backup.as_file_mut())?;
        backup.as_file().sync_all()?;
        Some(backup)
    } else {
        None
    };
    // Stage publication on the destination filesystem, even for separately mounted session directories.
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    file.rewind()?;
    io::copy(file, staged.as_file_mut())?;
    staged.as_file().sync_all()?;
    match policy {
        ImportPolicy::Reject(expected) => {
            let discovered = find(home, &manifest.session_id);
            // Fingerprint the known path even when its changed header no longer
            // identifies this session.
            let live = existing.clone().map(LocalSnapshot::read).transpose();
            let live = match live {
                Err(ClientError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                    return Err(local_conflict());
                }
                result => result?,
            };
            if live != expected || discovered? != existing {
                return Err(local_conflict());
            }
        }
        ImportPolicy::KeepLocalBackup {
            expected,
            directory,
            local,
            unpublished,
        } => {
            let live = snapshot(home, &manifest.session_id)?;
            if live.as_ref().map(|snapshot| &snapshot.path) != existing.as_ref() {
                return Err(local_conflict());
            }
            if let (Some(live_snapshot), Some(rollback)) = (&live, &rollback) {
                // The rollback copy also provides the user backup. Confirm it
                // contains the live bytes before using it for either purpose.
                let (len, sha256) = digest(rollback.reopen()?)?;
                if len != live_snapshot.len || sha256 != live_snapshot.sha256 {
                    return Err(local_conflict());
                }
                if unpublished || live != expected {
                    backup(
                        rollback.path(),
                        &directory,
                        &manifest.session_id,
                        local.as_ref(),
                    )?;
                    if snapshot(home, &manifest.session_id)?.as_ref() != Some(live_snapshot) {
                        return Err(local_conflict());
                    }
                }
            }
        }
        ImportPolicy::Replace => {}
    }
    if existing.as_ref() == Some(&destination) {
        staged.persist(&destination).map_err(|error| error.error)?;
    } else {
        staged
            .persist_noclobber(&destination)
            .map_err(|error| error.error)?;
        if let Some(previous) = existing.as_ref()
            && let Err(error) = fs::remove_file(previous)
        {
            fs::remove_file(&destination)?;
            return Err(error.into());
        }
    }
    Ok(ImportRollback {
        destination,
        previous: existing,
        backup: rollback,
    })
}
