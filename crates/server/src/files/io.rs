use crate::{Checked, Result};
use cap_std::fs::{Dir, File, MetadataExt, OpenOptions, OpenOptionsExt};
use remote_codex_protocol::{
    DirectoryEntry, DirectoryPage, FILE_CHUNK, Fault, FileChunk, FileTailChunk, MAX_TEXT_FILE,
};
use rustix::fs::{Mode, OFlags, openat};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    ffi::OsStr,
    io::{Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
};

pub(super) fn relative(path: &str, allow_root: bool) -> Result<PathBuf> {
    let path = Path::new(path);
    if path.is_absolute()
        || path
            .components()
            .any(|p| matches!(p, Component::ParentDir | Component::Prefix(_)))
        || path
            .as_os_str()
            .to_string_lossy()
            .chars()
            .any(char::is_control)
        || (!allow_root && (path.as_os_str().is_empty() || path == Path::new(".")))
    {
        return Err(Fault::new(
            "INVALID_FILE_PATH",
            "Choose a path inside this workspace.",
        ));
    }
    Ok(if path.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        path.into()
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Stamp {
    identity: (u64, u64),
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    pub(super) fn matches_after_rename(self, before: Self) -> bool {
        // Linking and renaming can change ctime on the same inode.
        self.identity == before.identity
            && self.len == before.len
            && self.modified == before.modified
    }
}

#[derive(Default)]
pub(super) struct RevisionCache(VecDeque<(Stamp, String)>);

impl RevisionCache {
    pub(super) fn get(&self, stamp: Stamp) -> Option<&str> {
        self.0
            .iter()
            .find(|(key, _)| *key == stamp)
            .map(|(_, revision)| revision.as_str())
    }

    pub(super) fn insert(&mut self, stamp: Stamp, revision: String) {
        self.invalidate(stamp);
        if self.0.len() == 64 {
            self.0.pop_front();
        }
        self.0.push_back((stamp, revision));
    }

    fn invalidate(&mut self, stamp: Stamp) {
        self.0.retain(|(key, _)| *key != stamp);
    }
}

pub(crate) fn open_dir_nofollow(parent: &Dir, name: &OsStr) -> std::io::Result<Dir> {
    let fd = openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    Ok(Dir::from_std_file(fd.into()))
}

pub(crate) fn open_file_nofollow(parent: &Dir, name: &OsStr) -> std::io::Result<File> {
    let fd = openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    Ok(File::from_std(fd.into()))
}

pub(super) fn open(dir: &Dir, path: &Path) -> Result<File> {
    dir.open_with(
        path,
        OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NONBLOCK),
    )
    .checked("FILE_READ", "Cannot open this workspace file.")
}

pub(super) fn stamp(file: &File) -> Result<Stamp> {
    file_stamp(file, MAX_TEXT_FILE as u64)
}

fn file_stamp(file: &File, max_len: u64) -> Result<Stamp> {
    let meta = file
        .metadata()
        .checked("FILE_READ", "Cannot inspect this file.")?;
    if !meta.is_file() || meta.len() > max_len {
        return Err(Fault::new(
            "FILE_TOO_LARGE",
            "The editor supports regular UTF-8 files up to 4 MiB.",
        ));
    }
    Ok(Stamp {
        identity: (meta.dev(), meta.ino()),
        len: meta.len(),
        modified: (meta.mtime(), meta.mtime_nsec()),
        changed: (meta.ctime(), meta.ctime_nsec()),
    })
}

pub(super) fn read_tail(
    dir: &Dir,
    path: &str,
    max_bytes: u64,
    end_offset: Option<u64>,
) -> Result<FileTailChunk> {
    let mut file = open(dir, &relative(path, false)?)?;
    let before = file_stamp(&file, u64::MAX)?;
    let end = end_offset.unwrap_or(before.len).min(before.len);
    let start = end.saturating_sub(max_bytes.min(256 * 1024));
    file.seek(SeekFrom::Start(start))
        .checked("FILE_READ", "Cannot seek in this file.")?;
    let mut bytes = Vec::with_capacity((end - start) as usize);
    (&mut file)
        .take(end - start)
        .read_to_end(&mut bytes)
        .checked("FILE_READ", "Cannot read this file.")?;
    if bytes.len() as u64 != end - start {
        return Err(super::staging::conflict());
    }
    // The start may fall inside a UTF-8 code point. A subsequent page ends
    // at the adjusted start, so it can include that code point in full.
    let skip = if start == 0 {
        0
    } else {
        bytes
            .iter()
            .take(3)
            .take_while(|byte| **byte & 0xc0 == 0x80)
            .count()
    };
    let invalid = || Fault::new("FILE_BINARY", "The tail viewer supports UTF-8 text files.");
    if bytes.contains(&0) {
        return Err(invalid());
    }
    let text = match std::str::from_utf8(&bytes[skip..]) {
        Ok(text) => text,
        Err(error) if error.error_len().is_none() && end < before.len => {
            let boundary = skip + error.valid_up_to();
            let partial = &bytes[boundary..];
            let width = partial[0].leading_ones() as usize;
            let remaining = width - partial.len();
            if before.len - end < remaining as u64 {
                return Err(invalid());
            }
            let mut scalar = [0; 4];
            scalar[..partial.len()].copy_from_slice(partial);
            file.read_exact(&mut scalar[partial.len()..width])
                .checked("FILE_READ", "Cannot read this file.")?;
            std::str::from_utf8(&scalar[..width]).map_err(|_| invalid())?;
            std::str::from_utf8(&bytes[skip..boundary]).map_err(|_| invalid())?
        }
        Err(_) => return Err(invalid()),
    };
    // Sample the header too, so a binary file with an ASCII suffix is rejected.
    // Only the sampled ranges are inspected, even for multi-gigabyte logs.
    if start > 0 {
        let mut header = [0; 4096];
        let prefix = &mut header[..start.min(4096) as usize];
        file.seek(SeekFrom::Start(0))
            .checked("FILE_READ", "Cannot seek in this file.")?;
        file.read_exact(prefix)
            .checked("FILE_READ", "Cannot read this file.")?;
        if prefix.contains(&0) {
            return Err(invalid());
        }
    }
    if file_stamp(&file, u64::MAX)? != before {
        return Err(super::staging::conflict());
    }
    let start_offset = start + skip as u64;
    Ok(FileTailChunk {
        path: path.into(),
        text: text.into(),
        start_offset,
        end_offset: start_offset + text.len() as u64,
        total_bytes: before.len,
        truncated_head: start_offset > 0,
        // This metadata revision fences paging without hashing the full log.
        revision: format!(
            "tail:{:?}:{:?}:{:?}:{}",
            before.identity, before.modified, before.changed, before.len,
        ),
    })
}

pub(super) fn read_chunk(
    dir: &Dir,
    path: &Path,
    offset: u64,
    expected: Option<&str>,
    cache: &mut RevisionCache,
) -> Result<FileChunk> {
    let mut file = open(dir, path)?;
    let mut before = stamp(&file)?;
    if let Some(revision) = cache.get(before) {
        check_revision(expected, revision)?;
        check_offset(offset, before.len)?;
        file.seek(SeekFrom::Start(offset))
            .checked("FILE_READ", "Cannot seek in this file.")?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(FILE_CHUNK as u64)
            .read_to_end(&mut bytes)
            .checked("FILE_READ", "Cannot read this file.")?;
        let after = stamp(&file)?;
        if before == after && bytes.len() as u64 == (before.len - offset).min(FILE_CHUNK as u64) {
            return Ok(FileChunk {
                bytes,
                revision: revision.into(),
                length: before.len,
            });
        }
        cache.invalidate(before);
        before = after;
    }
    let chunk = scan(&mut file, before, offset, FILE_CHUNK)?;
    cache.insert(before, chunk.revision.clone());
    check_revision(expected, &chunk.revision)?;
    check_offset(offset, chunk.length)?;
    Ok(chunk)
}

pub(super) fn scan(file: &mut File, before: Stamp, offset: u64, limit: usize) -> Result<FileChunk> {
    file.seek(SeekFrom::Start(0))
        .checked("FILE_READ", "Cannot seek in this file.")?;
    let mut input = (&mut *file).take(MAX_TEXT_FILE as u64 + 1);
    let mut buffer = [0; 64 * 1024];
    let mut hash = Sha256::new();
    let end = offset.saturating_add(limit as u64).min(before.len);
    let mut bytes = Vec::with_capacity(end.saturating_sub(offset) as usize);
    let mut position = 0;
    loop {
        let read = input
            .read(&mut buffer)
            .checked("FILE_READ", "Cannot read this file.")?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
        let next = position + read as u64;
        let start = position.max(offset);
        let stop = next.min(end);
        if start < stop {
            bytes.extend_from_slice(
                &buffer[(start - position) as usize..(stop - position) as usize],
            );
        }
        position = next;
    }
    if position > MAX_TEXT_FILE as u64 {
        return Err(Fault::new("FILE_TOO_LARGE", "File exceeds 4 MiB."));
    }
    if position != before.len || stamp(file)? != before {
        return Err(super::staging::conflict());
    }
    Ok(FileChunk {
        bytes,
        revision: format!("{:x}", hash.finalize()),
        length: position,
    })
}

fn check_revision(expected: Option<&str>, actual: &str) -> Result<()> {
    if expected.is_some_and(|value| value != actual) {
        return Err(super::staging::conflict());
    }
    Ok(())
}

fn check_offset(offset: u64, length: u64) -> Result<()> {
    if offset > length {
        return Err(Fault::new("FILE_OFFSET", "Invalid read offset."));
    }
    Ok(())
}

pub(super) fn revision(dir: &Dir, path: &Path) -> Result<Option<String>> {
    match dir.symlink_metadata(path) {
        Ok(_) => {
            let mut file = open(dir, path)?;
            let before = stamp(&file)?;
            Ok(Some(scan(&mut file, before, 0, 0)?.revision))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(Fault::new(
            "FILE_READ",
            "Cannot inspect the destination file.",
        )),
    }
}

pub(super) fn list(dir: &Dir, path: &str) -> Result<DirectoryPage> {
    let relative = relative(path, true)?;
    let mut entries = Vec::new();
    let mut truncated = false;
    let mut encoded_size = 0;
    for entry in dir
        .read_dir(&relative)
        .checked("DIRECTORY_READ", "Cannot list this directory.")?
    {
        if entries.len() == 2000 {
            truncated = true;
            break;
        }
        let entry = entry.checked("DIRECTORY_READ", "Cannot inspect a directory entry.")?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.chars().any(char::is_control) {
            continue;
        }
        let child = relative.join(&name);
        let metadata = dir
            .symlink_metadata(&child)
            .checked("DIRECTORY_READ", "Cannot inspect a directory entry.")?;
        let resolved = dir.metadata(&child).ok();
        let entry = DirectoryEntry {
            name,
            path: child.to_string_lossy().trim_start_matches("./").into(),
            directory: resolved.as_ref().is_some_and(|m| m.is_dir()),
            symlink: metadata.is_symlink(),
            size: metadata.len(),
        };
        // JSON escapes and long parent paths count toward the wire budget too.
        encoded_size += serde_json::to_vec(&entry)
            .map_err(|_| Fault::new("DIRECTORY_READ", "Cannot encode directory entry."))?
            .len()
            + 1;
        if encoded_size > 512 * 1024 {
            truncated = true;
            break;
        }
        entries.push(entry);
    }
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(DirectoryPage { entries, truncated })
}
