use super::io;
use crate::{Checked, Result};
use cap_std::fs::{Dir, File, MetadataExt, OpenOptions, OpenOptionsExt};
use remote_codex_protocol::{Fault, MAX_TEXT_FILE};
use std::{
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub(super) struct Staged {
    pub owner: String,
    pub workspace: String,
    pub expires: Instant,
    parent: Dir,
    parent_rel: PathBuf,
    parent_identity: (u64, u64),
    destination: PathBuf,
    temporary: Option<PathBuf>,
    file: File,
    expected: Option<String>,
    binary_attachment: bool,
    length: u64,
    written: u64,
}

impl Staged {
    pub(super) fn new(
        dir: &Dir,
        owner: &str,
        workspace: &str,
        path: &str,
        expected: Option<String>,
        length: u64,
    ) -> Result<Self> {
        if length > MAX_TEXT_FILE as u64 {
            return Err(Fault::new("FILE_TOO_LARGE", "File exceeds 4 MiB."));
        }
        let path = io::relative(path, false)?;
        let path = if dir.symlink_metadata(&path).is_ok() {
            dir.canonicalize(&path)
                .checked("FILE_PATH", "File must stay inside the workspace.")?
        } else {
            path
        };
        // Preserve the editor's UTF-8 contract outside new Composer attachments.
        let binary_attachment = expected.is_none()
            && path.parent() == Some(Path::new(".remote-codex/attachments"))
            && matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("png" | "jpg" | "webp" | "gif")
            );
        let parent_rel = dir
            .canonicalize(
                path.parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(Path::new(".")),
            )
            .checked(
                "FILE_PATH",
                "Cannot resolve the destination directory inside the workspace.",
            )?;
        let parent = open_parent(dir, &parent_rel)
            .checked("FILE_PATH", "Cannot open the destination directory.")?;
        let parent_metadata = parent
            .dir_metadata()
            .checked("FILE_PATH", "Cannot inspect the destination directory.")?;
        let destination = PathBuf::from(
            path.file_name()
                .ok_or_else(|| Fault::new("FILE_PATH", "Invalid filename."))?,
        );
        if io::revision(&parent, &destination)? != expected {
            return Err(conflict());
        }
        let temporary = PathBuf::from(format!(".remote-codex-{}.tmp", uuid::Uuid::new_v4()));
        let file = parent
            .open_with(
                &temporary,
                OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .mode(0o600),
            )
            .checked("FILE_WRITE", "Cannot stage this file.")?;
        if let Ok(meta) = parent.metadata(&destination) {
            file.set_permissions(meta.permissions())
                .checked("FILE_WRITE", "Cannot preserve file permissions.")?;
        }
        Ok(Self {
            owner: owner.into(),
            workspace: workspace.into(),
            expires: Instant::now() + Duration::from_secs(120),
            parent,
            parent_rel,
            parent_identity: (parent_metadata.dev(), parent_metadata.ino()),
            destination,
            temporary: Some(temporary),
            file,
            expected,
            binary_attachment,
            length,
            written: 0,
        })
    }
    pub(super) fn write(&mut self, offset: u64, bytes: &[u8]) -> Result<()> {
        if offset != self.written
            || bytes.len() > remote_codex_protocol::FILE_CHUNK
            || self.written + bytes.len() as u64 > self.length
        {
            return Err(Fault::new(
                "FILE_WRITE_SEQUENCE",
                "Upload chunk is out of sequence.",
            ));
        }
        self.file
            .write_all(bytes)
            .checked("FILE_WRITE", "Cannot write file contents.")?;
        self.written += bytes.len() as u64;
        self.expires = Instant::now() + Duration::from_secs(120);
        Ok(())
    }
    pub(super) fn commit(mut self, dir: &Dir, cache: &mut io::RevisionCache) -> Result<String> {
        if self.written != self.length {
            return Err(Fault::new(
                "FILE_WRITE_INCOMPLETE",
                "File upload is incomplete.",
            ));
        }
        self.file
            .sync_all()
            .checked("FILE_WRITE", "Cannot flush file contents.")?;
        let before = io::stamp(&self.file)?;
        let staged = io::scan(&mut self.file, before, 0, MAX_TEXT_FILE)?;
        if !self.binary_attachment {
            std::str::from_utf8(&staged.bytes).map_err(|_| {
                Fault::new("FILE_ENCODING", "The editor supports UTF-8 text files.")
            })?;
        }
        if staged.length != self.length || io::stamp(&self.file)? != before {
            return Err(conflict());
        }
        let temporary = self.temporary.as_deref().ok_or_else(conflict)?;
        let parent = open_parent(dir, &self.parent_rel).map_err(|_| conflict())?;
        let metadata = parent.dir_metadata().map_err(|_| conflict())?;
        if (metadata.dev(), metadata.ino()) != self.parent_identity {
            return Err(conflict());
        }
        if io::revision(&parent, &self.destination)? != self.expected {
            return Err(conflict());
        }
        if self.expected.is_none() {
            // A concurrent creator must never be overwritten.
            parent
                .hard_link(temporary, &parent, &self.destination)
                .checked(
                    "FILE_CONFLICT",
                    "The destination was created by another writer.",
                )?;
            parent.remove_file(temporary).map_err(|_| {
                Fault::unknown(
                    "File was created but upload cleanup failed. Reload before saving again.",
                )
            })?;
        } else {
            parent
                .rename(temporary, &parent, &self.destination)
                .checked("FILE_WRITE", "Cannot replace this file.")?;
        }
        self.temporary = None;
        // Linux capability directories may use O_PATH, which cannot be fsynced.
        // Reopen the same anchored directory with a readable descriptor.
        parent.open_with(".", OpenOptions::new().read(true))
            .and_then(|directory| directory.sync_all())
            .map_err(|_| Fault::unknown("File was replaced but directory durability could not be confirmed. Reload before saving again."))?;
        if let Ok(after) = io::stamp(&self.file)
            && after.matches_after_rename(before)
        {
            cache.insert(after, staged.revision.clone());
        }
        Ok(staged.revision)
    }
}

fn open_parent(dir: &Dir, path: &Path) -> std::io::Result<Dir> {
    path.iter().try_fold(dir.try_clone()?, |parent, name| {
        io::open_dir_nofollow(&parent, name)
    })
}

impl Drop for Staged {
    fn drop(&mut self) {
        if let Some(temporary) = &self.temporary {
            let _ = self.parent.remove_file(temporary);
        }
    }
}
pub(super) fn conflict() -> Fault {
    Fault::new(
        "FILE_CONFLICT",
        "This file changed remotely. Compare it with your edits before saving.",
    )
}
