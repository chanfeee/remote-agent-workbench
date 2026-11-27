use super::io;
use crate::{Checked, Result};
use cap_std::fs::{Dir, Metadata, MetadataExt};
use remote_codex_protocol::{Fault, RemoveTreeResult};
use std::{
    ffi::{OsStr, OsString},
    path::Path,
};

const MAX_ENTRIES: u64 = 5000;
const MAX_DEPTH: usize = 128;

pub(super) fn remove(root: &Dir, path: &str, revision: Option<&str>) -> Result<RemoveTreeResult> {
    let path = io::relative(path, false)?;
    let mut parts = path.iter().filter(|part| *part != OsStr::new("."));
    let mut parent = root
        .try_clone()
        .checked("FILE_REMOVE", "Cannot open this workspace.")?;
    let mut name = parts.next().ok_or_else(|| {
        Fault::new(
            "INVALID_FILE_PATH",
            "Choose an entry inside this workspace.",
        )
    })?;
    for child in parts {
        parent = io::open_dir_nofollow(&parent, name).checked(
            "FILE_REMOVE",
            "Cannot open the parent directory without following symlinks.",
        )?;
        name = child;
    }

    let mut removed = 0;
    let tree = inspect(&parent, name, 0, &mut removed)?;
    if let Some(revision) = revision {
        if tree.children.is_some() {
            return Err(Fault::new(
                "FILE_REMOVE",
                "Only files have an editor revision.",
            ));
        }
        let mut file = io::open_file_nofollow(&parent, name)
            .checked("FILE_REMOVE", "Cannot open this file.")?;
        tree.check(
            &file
                .metadata()
                .checked("FILE_REMOVE", "Cannot inspect this file.")?,
        )?;
        let before = io::stamp(&file)?;
        if io::scan(&mut file, before, 0, 0)?.revision != revision {
            return Err(super::staging::conflict());
        }
    }
    erase(&parent, &tree)?;
    Ok(RemoveTreeResult { removed })
}

struct Node {
    name: OsString,
    identity: (u64, u64),
    children: Option<Vec<Node>>,
}

impl Node {
    fn check(&self, metadata: &Metadata) -> Result<()> {
        if metadata.is_symlink() || self.identity != (metadata.dev(), metadata.ino()) {
            return Err(super::staging::conflict());
        }
        Ok(())
    }
}

fn inspect(parent: &Dir, name: &OsStr, depth: usize, count: &mut u64) -> Result<Node> {
    *count += 1;
    if *count > MAX_ENTRIES || depth >= MAX_DEPTH {
        return Err(Fault::new(
            "FILE_REMOVE_LIMIT",
            "This directory tree exceeds the recursive delete limit.",
        ));
    }
    let meta = parent
        .symlink_metadata(Path::new(name))
        .checked("FILE_REMOVE", "Cannot inspect this entry.")?;
    if meta.is_symlink() {
        return Err(Fault::new(
            "FILE_REMOVE_SYMLINK",
            "Recursive delete cannot include symbolic links.",
        ));
    }
    let mut node = Node {
        name: name.into(),
        identity: (meta.dev(), meta.ino()),
        children: None,
    };
    if meta.is_dir() {
        let dir = io::open_dir_nofollow(parent, name)
            .checked("FILE_REMOVE", "Cannot open this directory.")?;
        node.check(
            &dir.dir_metadata()
                .checked("FILE_REMOVE", "Cannot inspect this directory.")?,
        )?;
        let mut children = Vec::new();
        for entry in dir
            .entries()
            .checked("FILE_REMOVE", "Cannot list this directory.")?
        {
            let entry = entry.checked("FILE_REMOVE", "Cannot inspect a directory entry.")?;
            children.push(inspect(&dir, &entry.file_name(), depth + 1, count)?);
        }
        node.children = Some(children);
    }
    Ok(node)
}

fn erase(parent: &Dir, node: &Node) -> Result<()> {
    let path = Path::new(&node.name);
    if let Some(children) = &node.children {
        let dir = io::open_dir_nofollow(parent, &node.name)
            .checked("FILE_REMOVE", "Cannot open this directory.")?;
        node.check(
            &dir.dir_metadata()
                .checked("FILE_REMOVE", "Cannot inspect this directory.")?,
        )?;
        for child in children {
            erase(&dir, child)?;
        }
    }
    node.check(
        &parent
            .symlink_metadata(path)
            .checked("FILE_REMOVE", "Cannot inspect this entry.")?,
    )?;
    if node.children.is_some() {
        parent.remove_dir(path)
    } else {
        parent.remove_file(path)
    }
    .checked("FILE_REMOVE", "Cannot remove this entry.")
}
