use super::{
    MAX_DEPTH, MAX_ENTRIES, MAX_FILE_BYTES, MAX_FILES, MAX_SCAN_TIME, MAX_SNAPSHOT_BYTES, Snapshot,
};
use crate::{config::directory_identity, files::io};
use cap_std::fs::{Dir, MetadataExt};
use remote_codex_protocol::transfer::RootIdentity;
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

struct Directory {
    stamp: Stamp,
    entries: Vec<(OsString, Entry)>,
}

enum Entry {
    Directory(Directory),
    File(Stamp),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    mode: u32,
    length: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    fn from(metadata: &cap_std::fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            mode: metadata.mode(),
            length: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

struct Scan<'a> {
    snapshot: &'a mut Snapshot,
    previous: Option<&'a Snapshot>,
    started: Instant,
    visited: usize,
    read_bytes: usize,
}

pub(super) fn capture(root: &Path, previous: Option<&Snapshot>) -> Option<Snapshot> {
    let started = Instant::now();
    if !root.is_absolute() {
        return None;
    }
    let canonical = fs::canonicalize(root).ok()?;
    if canonical != root {
        return None;
    }
    let root = canonical;
    let root_text = root.to_str()?;
    if root_text.chars().any(char::is_control) {
        return None;
    }
    let dir = Dir::open_ambient_dir(&root, cap_std::ambient_authority()).ok()?;
    let identity = directory_identity(&dir).ok()?;
    let root_stamp = Stamp::from(&dir.dir_metadata().ok()?);
    let mut snapshot = Snapshot {
        root,
        identity,
        files: Default::default(),
        opaque: Default::default(),
    };
    let mut scan = Scan {
        snapshot: &mut snapshot,
        previous,
        started,
        visited: 0,
        read_bytes: 0,
    };
    let tree = walk(&dir, Path::new(""), 0, root_stamp, &mut scan)?;
    if !verify_snapshot(
        &dir,
        &scan.snapshot.root,
        &scan.snapshot.identity,
        &tree,
        scan.started,
    ) {
        return None;
    }
    Some(snapshot)
}

fn walk(
    dir: &Dir,
    prefix: &Path,
    depth: usize,
    stamp: Stamp,
    scan: &mut Scan<'_>,
) -> Option<Directory> {
    let mut tree = Directory {
        stamp,
        entries: Vec::new(),
    };
    let entries = match dir.entries() {
        Ok(entries) => entries,
        Err(_) => {
            scan.snapshot.opaque.insert(prefix.to_owned());
            return Some(tree);
        }
    };
    for entry in entries {
        if over_budget(scan) {
            return None;
        }
        scan.visited += 1;
        if scan.visited > MAX_ENTRIES {
            return None;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => {
                scan.snapshot.opaque.insert(prefix.to_owned());
                continue;
            }
        };
        let name = entry.file_name();
        let Some(name_text) = name.to_str() else {
            // An unrepresentable entry might be a rename of a previously
            // representable file. Ignore this directory's subtree for diffing.
            scan.snapshot.opaque.insert(prefix.to_owned());
            continue;
        };
        if name_text.chars().any(char::is_control) {
            scan.snapshot.opaque.insert(prefix.to_owned());
            continue;
        }
        let path = prefix.join(name_text);
        let metadata = match dir.symlink_metadata(name_text) {
            Ok(metadata) => metadata,
            Err(_) => {
                scan.snapshot.opaque.insert(prefix.to_owned());
                continue;
            }
        };
        if metadata.file_type().is_symlink()
            || ignored_component(name_text)
            || sensitive_name(name_text)
        {
            scan.snapshot.opaque.insert(path);
            continue;
        }
        if metadata.is_dir() {
            if depth >= MAX_DEPTH {
                scan.snapshot.opaque.insert(path);
                continue;
            }
            let child = match io::open_dir_nofollow(dir, &name) {
                Ok(child) => child,
                Err(_) => {
                    scan.snapshot.opaque.insert(path);
                    continue;
                }
            };
            let stamp = match child.dir_metadata() {
                Ok(metadata) => Stamp::from(&metadata),
                Err(_) => {
                    scan.snapshot.opaque.insert(path);
                    continue;
                }
            };
            let child_tree = walk(&child, &path, depth + 1, stamp, scan)?;
            tree.entries.push((name, Entry::Directory(child_tree)));
            continue;
        }
        if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
            scan.snapshot.opaque.insert(path);
            continue;
        }
        let length = usize::try_from(metadata.len()).ok()?;
        if scan.snapshot.files.len() >= MAX_FILES
            || scan.read_bytes.saturating_add(length) > MAX_SNAPSHOT_BYTES
        {
            return None;
        }
        scan.read_bytes = scan.read_bytes.saturating_add(length);
        let mut file = match io::open_file_nofollow(dir, &name) {
            Ok(file) => file,
            Err(_) => {
                scan.snapshot.opaque.insert(path);
                continue;
            }
        };
        let before = match file.metadata() {
            Ok(metadata) => Stamp::from(&metadata),
            Err(_) => {
                scan.snapshot.opaque.insert(path);
                continue;
            }
        };
        if before != Stamp::from(&metadata) {
            scan.snapshot.opaque.insert(path);
            continue;
        }
        let mut bytes = Vec::with_capacity(length);
        let read_result = file
            .by_ref()
            .take(metadata.len() + 1)
            .read_to_end(&mut bytes);
        let after = file.metadata().ok().map(|metadata| Stamp::from(&metadata));
        let current = dir
            .symlink_metadata(name_text)
            .ok()
            .map(|metadata| Stamp::from(&metadata));
        if read_result.is_err()
            || bytes.len() != length
            || after != Some(before)
            || current != Some(before)
        {
            scan.snapshot.opaque.insert(path);
            continue;
        }
        let Some(text) = snapshot_text(
            bytes,
            scan.previous.and_then(|previous| previous.files.get(&path)),
        ) else {
            scan.snapshot.opaque.insert(path);
            continue;
        };
        scan.snapshot.files.insert(path, text);
        tree.entries.push((name, Entry::File(before)));
    }
    Some(tree)
}

fn snapshot_text(bytes: Vec<u8>, previous: Option<&Arc<String>>) -> Option<Arc<String>> {
    // Stamps can miss changes on filesystems with coarse timestamps. Only an
    // exact match to freshly read bytes can reuse the previous content checks.
    if let Some(text) = previous.filter(|text| text.as_bytes() == bytes.as_slice()) {
        return Some(Arc::clone(text));
    }
    let text = String::from_utf8(bytes).ok()?;
    (!text.contains('\0')
        && !text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
        && !sensitive_content(&text))
    .then(|| Arc::new(text))
}

fn verify_snapshot(
    root_dir: &Dir,
    root: &Path,
    identity: &RootIdentity,
    tree: &Directory,
    started: Instant,
) -> bool {
    if started.elapsed() >= MAX_SCAN_TIME
        || directory_identity(root_dir).ok().as_ref() != Some(identity)
    {
        return false;
    }
    let live_path = match fs::canonicalize(root) {
        Ok(path) if path == root => path,
        _ => return false,
    };
    let live_root = match Dir::open_ambient_dir(live_path, cap_std::ambient_authority()) {
        Ok(dir) if directory_identity(&dir).ok().as_ref() == Some(identity) => dir,
        _ => return false,
    };
    verify_directory(&live_root, tree, started)
}

fn verify_directory(dir: &Dir, tree: &Directory, started: Instant) -> bool {
    let matches_stamp = || {
        dir.dir_metadata()
            .ok()
            .map(|metadata| Stamp::from(&metadata))
            == Some(tree.stamp)
    };
    if started.elapsed() >= MAX_SCAN_TIME || !matches_stamp() {
        return false;
    }
    // A pinned directory handle can survive a rename. Recheck the parent
    // after its children so a change to their names invalidates the capture.
    for (name, entry) in &tree.entries {
        if started.elapsed() >= MAX_SCAN_TIME {
            return false;
        }
        let matches_entry = match entry {
            Entry::Directory(child) => io::open_dir_nofollow(dir, name)
                .is_ok_and(|opened| verify_directory(&opened, child, started)),
            Entry::File(stamp) => verify_file(dir, name, *stamp),
        };
        if !matches_entry {
            return false;
        }
    }
    matches_stamp() && started.elapsed() < MAX_SCAN_TIME
}

fn verify_file(dir: &Dir, name: &OsStr, stamp: Stamp) -> bool {
    if !dir
        .symlink_metadata(name)
        .is_ok_and(|meta| meta.is_file() && Stamp::from(&meta) == stamp)
    {
        return false;
    }
    io::open_file_nofollow(dir, name)
        .and_then(|file| file.metadata())
        .is_ok_and(|meta| Stamp::from(&meta) == stamp)
}

fn over_budget(scan: &Scan<'_>) -> bool {
    scan.started.elapsed() >= MAX_SCAN_TIME
}

pub(super) fn is_opaque(opaque: &BTreeSet<PathBuf>, path: &Path) -> bool {
    path.ancestors().any(|ancestor| opaque.contains(ancestor))
}

fn ignored_component(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | ".hg"
            | ".svn"
            | ".jj"
            | "node_modules"
            | "target"
            | "vendor"
            | "dist"
            | "build"
            | ".venv"
            | "venv"
            | "__pycache__"
            | ".cache"
            | ".artifacts"
            | ".tox"
            | ".next"
            | ".turbo"
            | "coverage"
            | ".gradle"
            | ".codex"
            | ".remote-codex"
            | ".ssh"
            | ".aws"
            | ".azure"
            | ".gnupg"
            | ".kube"
            | ".docker"
            | ".config"
    )
}

fn sensitive_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or_default();
    lower == ".env"
        || lower.starts_with(".env.")
        || matches!(
            lower.as_str(),
            ".netrc" | ".npmrc" | ".pypirc" | "authorized_keys" | "known_hosts"
        )
        || matches!(
            stem,
            "credential"
                | "credentials"
                | "secret"
                | "secrets"
                | "token"
                | "tokens"
                | "password"
                | "passwd"
                | "private_key"
                | "private-key"
                | "id_rsa"
                | "id_ed25519"
        )
        || [".pem", ".p12", ".pfx", ".key", ".keytab"]
            .iter()
            .any(|ext| lower.ends_with(ext))
}

fn sensitive_content(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("-----begin ") && lower.contains(" private key-----")
        || lower.contains("authorization: bearer ")
        || lower.lines().any(|line| {
            line.contains("aws_access_key_id") && line.contains("akia")
                || line.contains("aws_secret_access_key")
                    && credential_assignment(line, "aws_secret_access_key")
        })
    {
        return true;
    }
    lower.lines().any(|line| {
        [
            "api_key",
            "api-key",
            "access_token",
            "refresh_token",
            "auth_token",
            "client_secret",
            "password",
            "passwd",
            "credential",
            "secret",
            "token",
        ]
        .iter()
        .any(|marker| credential_assignment(line, marker))
    })
}

fn credential_assignment(line: &str, marker: &str) -> bool {
    let Some(index) = line.find(marker) else {
        return false;
    };
    let mut rest = line[index + marker.len()..].trim_start();
    if let Some(after_quote) = rest.strip_prefix(['"', '\'']) {
        rest = after_quote.trim_start();
    }
    let Some(after_separator) = rest.strip_prefix(['=', ':']) else {
        return false;
    };
    let value = after_separator.trim_start();
    let quoted = value.starts_with(['"', '\'']);
    let value = if quoted {
        value
            .get(1..)
            .and_then(|value| value.find(['"', '\'']).map(|end| &value[..end]))
    } else {
        value
            .split(|ch: char| {
                !ch.is_ascii_alphanumeric() && !matches!(ch, '_' | '-' | '.' | '/' | '+')
            })
            .next()
    };
    let Some(value) = value else {
        return false;
    };
    let placeholder = matches!(
        value.to_ascii_lowercase().as_str(),
        "changeme"
            | "change-me"
            | "placeholder"
            | "your-token"
            | "your_api_key"
            | "todo"
            | "none"
            | "null"
            | "undefined"
    );
    !placeholder
        && if quoted {
            value.len() >= 24
                && value.chars().any(|ch| ch.is_ascii_alphabetic())
                && value.chars().any(|ch| ch.is_ascii_digit())
        } else {
            value.len() >= 32
                && value.chars().any(|ch| ch.is_ascii_alphabetic())
                && value.chars().any(|ch| ch.is_ascii_digit())
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn verification_rejects_directory_replacement_permissions_and_symlinks()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("workspace");
        let nested = root.join("nested");
        let detached = temp.path().join("detached");
        fs::create_dir_all(&nested)?;
        let dir = Dir::open_ambient_dir(&root, cap_std::ambient_authority())?;
        let name = OsStr::new("nested");
        let original = io::open_dir_nofollow(&dir, name)?;
        let mut tree = Directory {
            stamp: Stamp::from(&dir.dir_metadata()?),
            entries: vec![(
                name.to_owned(),
                Entry::Directory(Directory {
                    stamp: Stamp::from(&original.dir_metadata()?),
                    entries: Vec::new(),
                }),
            )],
        };
        assert!(verify_directory(&dir, &tree, Instant::now()));
        let permissions = fs::metadata(&nested)?.permissions();
        fs::set_permissions(
            &nested,
            fs::Permissions::from_mode(permissions.mode() ^ 0o100),
        )?;
        assert!(!verify_directory(&dir, &tree, Instant::now()));
        fs::set_permissions(&nested, permissions)?;
        fs::rename(&nested, &detached)?;
        fs::create_dir(&nested)?;
        // Isolate the child checks from the root's own mutation checks.
        tree.stamp = Stamp::from(&dir.dir_metadata()?);
        assert!(!verify_directory(&dir, &tree, Instant::now()));
        fs::remove_dir(&nested)?;
        symlink(&detached, &nested)?;
        tree.stamp = Stamp::from(&dir.dir_metadata()?);
        assert!(!verify_directory(&dir, &tree, Instant::now()));
        Ok(())
    }
}
