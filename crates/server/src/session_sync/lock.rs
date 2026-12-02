use super::{SessionLock, open_dir_nofollow, regular_file};
use crate::{Checked, Result};
use cap_std::fs::{
    Dir, DirBuilder, DirBuilderExt, File, Metadata, MetadataExt, OpenOptions, OpenOptionsExt,
};
use remote_codex_protocol::Fault;
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read, Write},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const LOCK_OWNER: &str = "owner.json";
const LOCK_RECLAIMER: &str = "reclaimer.json";
const LOCK_CREATE_GRACE: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug, Deserialize, Serialize)]
struct LockLease {
    host_id: String,
    boot_id: String,
    pid: i32,
    started_at: u64,
    lease_id: String,
}

enum ExistingLock {
    Missing,
    Stale {
        device: u64,
        inode: u64,
        lease_id: Option<String>,
    },
    Busy(String),
}

pub(super) fn lock_directory<'a>(dir: &'a Dir, lock: &str) -> Result<SessionLock<'a>> {
    let path = format!("{lock}.d");
    let mut builder = DirBuilder::new();
    builder.mode(0o700);
    let lease = LockLease::current()?;
    match dir.create_dir_with(&path, &builder) {
        Ok(()) => create_directory_lock(dir, path, lease),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            match existing_lock(dir, &path, &lease)? {
                ExistingLock::Stale {
                    device,
                    inode,
                    lease_id,
                } if reclaim_stale_lock(dir, &path, &lease, device, inode, lease_id.clone())? => {
                    match dir.create_dir_with(&path, &builder) {
                        Ok(()) => create_directory_lock(dir, path, lease),
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                            Err(busy_existing_lock(dir, &path, &lease)?)
                        }
                        Err(error) => {
                            Err(error).checked("SYNC_IO", "cannot reserve synced session")
                        }
                    }
                }
                ExistingLock::Stale { .. } => Err(busy_existing_lock(dir, &path, &lease)?),
                ExistingLock::Busy(message) => Err(sync_busy_with(&message)),
                ExistingLock::Missing => match dir.create_dir_with(&path, &builder) {
                    Ok(()) => create_directory_lock(dir, path, lease),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        Err(busy_existing_lock(dir, &path, &lease)?)
                    }
                    Err(error) => Err(error).checked("SYNC_IO", "cannot reserve synced session"),
                },
            }
        }
        Err(error) => Err(error).checked("SYNC_IO", "cannot reserve synced session"),
    }
}

impl LockLease {
    fn current() -> Result<Self> {
        Ok(Self {
            host_id: crate::storage::recovery::host_id()?,
            boot_id: crate::storage::recovery::boot_id()?,
            pid: nix::unistd::getpid().as_raw(),
            started_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .checked("SYNC_IO", "system clock precedes the Unix epoch")?
                .as_secs(),
            lease_id: uuid::Uuid::new_v4().to_string(),
        })
    }
}

fn create_directory_lock<'a>(
    dir: &'a Dir,
    path: String,
    lease: LockLease,
) -> Result<SessionLock<'a>> {
    let lock_dir = open_dir_nofollow(dir, path.as_ref())
        .checked("SYNC_IO", "cannot open sync lock directory")?;
    write_lease(&lock_dir, LOCK_OWNER, &lease)?;
    let metadata = lock_dir
        .dir_metadata()
        .checked("SYNC_IO", "cannot inspect sync lock directory")?;
    match open_dir_nofollow(dir, path.as_ref()) {
        Ok(current) => {
            let current_metadata = current
                .dir_metadata()
                .checked("SYNC_IO", "cannot inspect sync lock directory")?;
            if current_metadata.dev() == metadata.dev()
                && current_metadata.ino() == metadata.ino()
                && read_lease(&current, LOCK_OWNER)?
                    .is_some_and(|owner| owner.lease_id == lease.lease_id)
                && regular_file(&current, LOCK_RECLAIMER)?.is_none()
            {
                Ok(SessionLock::Directory { dir, path })
            } else {
                Err(sync_busy_with(&format!(
                    "lock directory {path:?} changed while its owner record was being written; retry after the current recovery finishes"
                )))
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(sync_busy_with(&format!(
            "lock directory {path:?} was reclaimed while its owner record was being written; retry the sync"
        ))),
        Err(error) => Err(error).checked("SYNC_IO", "cannot verify sync lock directory"),
    }
}

fn write_lease(dir: &Dir, name: &str, lease: &LockLease) -> Result<()> {
    try_write_lease(dir, name, lease).checked("SYNC_IO", "cannot write sync lock lease")
}

fn try_write_lease(dir: &Dir, name: &str, lease: &LockLease) -> io::Result<()> {
    let temporary = format!(".{name}-{}.tmp", uuid::Uuid::new_v4());
    let bytes = serde_json::to_vec(lease).map_err(io::Error::other)?;
    let mut file = dir.open_with(
        &temporary,
        OpenOptions::new().write(true).create_new(true).mode(0o600),
    )?;
    let result = file
        .write_all(&bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| dir.rename(&temporary, dir, name));
    if result.is_err() {
        let _ = dir.remove_file(&temporary);
    }
    result
}

fn read_lease(dir: &Dir, name: &str) -> Result<Option<LockLease>> {
    let Some(file) = regular_file(dir, name)? else {
        return Ok(None);
    };
    decode_lease(file)
}

fn decode_lease(mut file: File) -> Result<Option<LockLease>> {
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(4097)
        .read_to_end(&mut bytes)
        .checked("SYNC_IO", "cannot read sync lock lease")?;
    if bytes.len() > 4096 {
        return Ok(None);
    }
    Ok(serde_json::from_slice(&bytes).ok())
}

fn age(metadata: &Metadata) -> Option<Duration> {
    metadata
        .modified()
        .ok()
        .map(cap_std::time::SystemTime::into_std)
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
}

fn lease_is_stale(lease: &LockLease, current: &LockLease) -> std::result::Result<bool, String> {
    if lease.host_id != current.host_id {
        return Err(format!(
            "owner host_id {:?}, pid {}; confirm sync has stopped on that node before manually removing this directory",
            lease.host_id, lease.pid
        ));
    }
    if !current.boot_id.is_empty() && !lease.boot_id.is_empty() && lease.boot_id != current.boot_id
    {
        return Ok(true);
    }
    if lease.pid <= 0 {
        return Err(format!(
            "owner host_id {:?}, pid {}; the recorded process identity is invalid, so the lock was preserved",
            lease.host_id, lease.pid
        ));
    }
    match nix::sys::signal::kill(nix::unistd::Pid::from_raw(lease.pid), None) {
        Err(nix::errno::Errno::ESRCH) => Ok(true),
        Ok(()) | Err(nix::errno::Errno::EPERM) => Err(format!(
            "owner host_id {:?}, pid {}; wait for or stop that process on this host before retrying",
            lease.host_id, lease.pid
        )),
        Err(error) => Err(format!(
            "owner host_id {:?}, pid {}; process liveness could not be confirmed ({error}), so the lock was preserved",
            lease.host_id, lease.pid
        )),
    }
}

fn existing_lock(dir: &Dir, path: &str, current: &LockLease) -> Result<ExistingLock> {
    let lock_dir = match open_dir_nofollow(dir, path.as_ref()) {
        Ok(lock_dir) => lock_dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(ExistingLock::Missing),
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => {
            return Err(Fault::new(
                "SYNC_INVALID_PATH",
                "invalid sync lock directory",
            ));
        }
        Err(error) => return Err(error).checked("SYNC_IO", "cannot inspect sync lock directory"),
    };
    let metadata = lock_dir
        .dir_metadata()
        .checked("SYNC_IO", "cannot inspect sync lock directory")?;
    let device = metadata.dev();
    let inode = metadata.ino();
    let age = age(&metadata);
    if let Some(owner) = read_lease(&lock_dir, LOCK_OWNER)? {
        return match lease_is_stale(&owner, current) {
            Ok(true) => Ok(ExistingLock::Stale {
                device,
                inode,
                lease_id: Some(owner.lease_id),
            }),
            Ok(false) => Ok(ExistingLock::Busy(format!(
                "session sync lock {path:?} is still owned by host_id {:?}, pid {}; retry after it releases the lock",
                owner.host_id, owner.pid
            ))),
            Err(message) => Ok(ExistingLock::Busy(format!(
                "session sync lock {path:?} is active; {message}"
            ))),
        };
    }
    if age.is_some_and(|age| age >= LOCK_CREATE_GRACE) {
        return Ok(ExistingLock::Stale {
            device,
            inode,
            lease_id: None,
        });
    }
    Ok(ExistingLock::Busy(format!(
        "session sync lock {path:?} has missing or unreadable owner metadata{}; wait for a creator to finish writing owner.json before retrying",
        age.map(|age| format!(" and is {age:?} old"))
            .unwrap_or_default()
    )))
}

fn reclaim_stale_lock(
    parent: &Dir,
    path: &str,
    current: &LockLease,
    device: u64,
    inode: u64,
    lease_id: Option<String>,
) -> Result<bool> {
    let lock_dir = match open_dir_nofollow(parent, path.as_ref()) {
        Ok(lock_dir) => lock_dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error).checked("SYNC_IO", "cannot reopen stale sync lock"),
    };
    let metadata = lock_dir
        .dir_metadata()
        .checked("SYNC_IO", "cannot inspect stale sync lock")?;
    if metadata.dev() != device || metadata.ino() != inode {
        return Ok(false);
    }
    let Some(marker) = acquire_reclaimer(&lock_dir, current)? else {
        return Ok(false);
    };
    let _reclaimer = RecoveryMarker {
        dir: &lock_dir,
        name: marker,
    };
    let observed_owner = read_lease(&lock_dir, LOCK_OWNER)?;
    let same_owner = match (lease_id.as_deref(), observed_owner.as_ref()) {
        (Some(expected), Some(owner)) => {
            expected == owner.lease_id && lease_is_stale(owner, current).is_ok_and(|stale| stale)
        }
        (None, None) => true,
        _ => false,
    };
    if !same_owner {
        return Ok(false);
    }
    for entry in lock_dir
        .entries()
        .checked("SYNC_IO", "cannot inspect stale sync lock contents")?
    {
        let entry = entry.checked("SYNC_IO", "cannot inspect stale sync lock contents")?;
        if !entry.file_name().to_str().is_some_and(known_lock_entry) {
            return Ok(false);
        }
    }
    let tombstone = format!(".{path}.reclaimed-{}", uuid::Uuid::new_v4());
    let current_path = match open_dir_nofollow(parent, path.as_ref()) {
        Ok(current_path) => current_path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error).checked("SYNC_IO", "cannot verify stale sync lock"),
    };
    let current_metadata = current_path
        .dir_metadata()
        .checked("SYNC_IO", "cannot verify stale sync lock")?;
    if current_metadata.dev() != device || current_metadata.ino() != inode {
        return Ok(false);
    }
    parent
        .rename(path, parent, &tombstone)
        .checked("SYNC_IO", "cannot detach stale sync lock directory")?;
    for entry in lock_dir
        .entries()
        .checked("SYNC_IO", "cannot inspect reclaimed sync lock")?
    {
        let entry = entry.checked("SYNC_IO", "cannot inspect reclaimed sync lock")?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !known_lock_entry(name) {
            return Ok(true);
        }
        lock_dir
            .remove_file(name)
            .checked("SYNC_IO", "cannot remove reclaimed sync lock metadata")?;
    }
    parent
        .remove_dir(&tombstone)
        .checked("SYNC_IO", "cannot remove reclaimed sync lock directory")?;
    Ok(true)
}

fn known_lock_entry(name: &str) -> bool {
    name == LOCK_OWNER
        || name == LOCK_RECLAIMER
        || name
            .strip_prefix("reclaimer-")
            .and_then(|suffix| suffix.strip_suffix(".json"))
            .is_some_and(|generation| generation.parse::<u64>().is_ok())
        || (name.starts_with(&format!(".{LOCK_OWNER}-")) && name.ends_with(".tmp"))
        || (name.starts_with(&format!(".{LOCK_RECLAIMER}-")) && name.ends_with(".tmp"))
}

struct RecoveryMarker<'a> {
    dir: &'a Dir,
    name: String,
}

impl Drop for RecoveryMarker<'_> {
    fn drop(&mut self) {
        let _ = self.dir.remove_file(&self.name);
    }
}

fn acquire_reclaimer(lock_dir: &Dir, current: &LockLease) -> Result<Option<String>> {
    let bytes =
        serde_json::to_vec(current).checked("SYNC_IO", "cannot encode sync recovery lease")?;
    let mut name = LOCK_RECLAIMER.to_owned();
    for generation in 1_u64.. {
        let started = Instant::now();
        match lock_dir.open_with(
            &name,
            OpenOptions::new().write(true).create_new(true).mode(0o600),
        ) {
            Ok(mut file) => {
                file.write_all(&bytes)
                    .and_then(|()| file.sync_all())
                    .checked("SYNC_IO", "cannot publish sync recovery lease")?;
                // An unreadable marker can be superseded after the creation grace.
                return Ok((started.elapsed() < LOCK_CREATE_GRACE).then_some(name));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error).checked("SYNC_IO", "cannot claim sync recovery"),
        }
        let Some(file) = regular_file(lock_dir, &name)? else {
            return Ok(None);
        };
        let metadata = file
            .metadata()
            .checked("SYNC_IO", "cannot inspect sync recovery marker")?;
        let stale = match decode_lease(file)? {
            Some(lease) => lease_is_stale(&lease, current).is_ok_and(|stale| stale),
            None => age(&metadata).is_some_and(|age| age >= LOCK_CREATE_GRACE),
        };
        if !stale {
            return Ok(None);
        }
        let Some(file) = regular_file(lock_dir, &name)? else {
            return Ok(None);
        };
        let observed = file
            .metadata()
            .checked("SYNC_IO", "cannot verify sync recovery marker")?;
        if observed.dev() != metadata.dev() || observed.ino() != metadata.ino() {
            return Ok(None);
        }
        // Keep stale markers until detachment. Unlinking a shared name after
        // checking its inode would let a delayed contender remove a live marker.
        name = format!("reclaimer-{generation}.json");
    }
    Ok(None)
}

fn busy_existing_lock(dir: &Dir, path: &str, current: &LockLease) -> Result<Fault> {
    Ok(match existing_lock(dir, path, current)? {
        ExistingLock::Busy(message) => sync_busy_with(&message),
        ExistingLock::Missing => sync_busy_with(&format!(
            "lock directory {path:?} changed during recovery; retry the sync"
        )),
        ExistingLock::Stale { .. } => sync_busy_with(&format!(
            "stale lock directory {path:?} is being recovered concurrently; retry shortly"
        )),
    })
}

fn sync_busy_with(diagnostic: &str) -> Fault {
    Fault::new(
        "SYNC_BUSY",
        &format!("session sync is publishing or reading this session; retry shortly. {diagnostic}"),
    )
}
