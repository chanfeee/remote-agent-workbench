mod diff;
mod scan;
#[cfg(test)]
mod tests;

use remote_codex_core::desktop::FileChange;
use remote_codex_protocol::{MAX_FRAME, transfer::RootIdentity};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_SCAN_TIME: Duration = Duration::from_millis(250);
const MAX_ENTRIES: usize = 4_096;
const MAX_FILES: usize = 1_024;
const MAX_DEPTH: usize = 24;
const MAX_FILE_BYTES: u64 = 512 * 1024;
const MAX_SNAPSHOT_BYTES: usize = 8 * 1024 * 1024;
// Keep margin for JSON escaping and the event envelope. The caller also checks
// the complete serialized event against MAX_FRAME before forwarding it.
const MAX_DIFF_BYTES: usize = MAX_FRAME / 8;
const MAX_CHANGED_FILES: usize = 128;
const MAX_LCS_CELLS: usize = 512 * 1024;
const CONTEXT_LINES: usize = 3;

/// A bounded, in-memory view of regular UTF-8 files below one bound workspace.
/// It never writes snapshots or source contents to disk.
pub(super) struct Snapshot {
    root: PathBuf,
    identity: RootIdentity,
    files: BTreeMap<PathBuf, scan::CapturedFile>,
    opaque: BTreeSet<PathBuf>,
    directories: BTreeMap<PathBuf, scan::Stamp>,
}

impl Snapshot {
    /// Capture only the canonical directory supplied by the session binding.
    /// Any traversal budget or consistency failure makes the whole snapshot
    /// unavailable so it cannot be mistaken for a complete before/after view.
    pub(super) fn capture(root: &Path) -> Option<Self> {
        scan::capture(root)
    }

    /// Return full-path unified patches only when the two complete snapshots
    /// refer to the same canonical workspace directory.
    pub(super) fn changes(&self, after: &Self) -> Vec<FileChange> {
        if self.root != after.root || self.identity != after.identity {
            return Vec::new();
        }
        let paths: BTreeSet<_> = self
            .files
            .keys()
            .chain(after.files.keys())
            .cloned()
            .collect();
        let mut changes = Vec::new();
        let mut bytes = 0usize;
        for path in paths {
            if scan::is_opaque(&self.opaque, &path) || scan::is_opaque(&after.opaque, &path) {
                continue;
            }
            let old = self.files.get(&path);
            let new = after.files.get(&path);
            if old.map(|file| file.text.as_str()) == new.map(|file| file.text.as_str()) {
                continue;
            }
            let Some(relative) = path.to_str() else {
                continue;
            };
            let Some(diff) = diff::unified_diff(
                relative,
                old.map(|file| file.text.as_str()),
                new.map(|file| file.text.as_str()),
            ) else {
                // Do not forward a partial or misleading set when one file
                // cannot be represented inside the shared protocol budget.
                return Vec::new();
            };
            bytes = bytes.saturating_add(diff.len());
            if bytes > MAX_DIFF_BYTES || changes.len() == MAX_CHANGED_FILES {
                return Vec::new();
            }
            let Some(path) = self.root.join(&path).to_str().map(str::to_owned) else {
                return Vec::new();
            };
            changes.push(FileChange { path, diff });
        }
        changes
    }
}
