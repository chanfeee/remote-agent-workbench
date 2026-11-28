use super::io;
use crate::{Checked, Result};
use cap_std::fs::{Dir, DirBuilder, DirBuilderExt, Metadata, MetadataExt};
use remote_codex_protocol::{Fault, RemoveTreeResult};
use rustix::{
    fs::{RenameFlags, renameat_with},
    io::Errno,
};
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
    if tree.children.is_some() {
        removed = remove_directory(root, &parent, &tree)?;
    } else {
        erase(&parent, &tree)?;
    }
    Ok(RemoveTreeResult { removed })
}

const QUARANTINED_TARGET: &str = "target";

fn remove_directory(root: &Dir, parent: &Dir, tree: &Node) -> Result<u64> {
    let quarantine = match Quarantine::move_from(root, parent, &tree.name) {
        Err(error) if error.raw_os_error() == Some(Errno::XDEV.raw_os_error()) => {
            Quarantine::move_from(parent, parent, &tree.name)
        }
        result => result,
    }
    .checked("FILE_REMOVE", "Cannot isolate this directory for removal.")?;

    let result = erase_quarantined(&quarantine, parent, tree);
    let cleanup = quarantine.base.remove_dir(&quarantine.name);
    let count = result?;
    cleanup.checked(
        "FILE_REMOVE",
        "Cannot remove the empty quarantine directory.",
    )?;
    Ok(count)
}

fn erase_quarantined(quarantine: &Quarantine<'_>, parent: &Dir, tree: &Node) -> Result<u64> {
    let mut count = 0;
    let inspected = inspect(
        &quarantine.dir,
        OsStr::new(QUARANTINED_TARGET),
        0,
        &mut count,
    )
    .and_then(|target| {
        if target.identity != tree.identity {
            return Err(super::staging::conflict());
        }
        Ok(target)
    });
    let target = match inspected {
        Ok(target) => target,
        Err(error) => {
            // Preserve a replacement that appeared at the original path during inspection.
            let _ = renameat_with(
                &quarantine.dir,
                QUARANTINED_TARGET,
                parent,
                &tree.name,
                RenameFlags::NOREPLACE,
            );
            return Err(error);
        }
    };
    erase(&quarantine.dir, &target)?;
    Ok(count)
}

struct Quarantine<'a> {
    base: &'a Dir,
    name: String,
    dir: Dir,
}

impl<'a> Quarantine<'a> {
    fn move_from(base: &'a Dir, parent: &Dir, target: &OsStr) -> std::io::Result<Self> {
        let name = format!(".remote-codex-rm-{}", uuid::Uuid::new_v4());
        base.create_dir_with(&name, DirBuilder::new().mode(0o700))?;
        let dir = io::open_dir_nofollow(base, OsStr::new(&name)).inspect_err(|_| {
            let _ = base.remove_dir(&name);
        })?;
        renameat_with(
            parent,
            target,
            &dir,
            QUARANTINED_TARGET,
            RenameFlags::NOREPLACE,
        )
        .inspect_err(|_| {
            let _ = base.remove_dir(&name);
        })?;
        Ok(Self { base, name, dir })
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn quarantine_rejects_moved_and_replaced_targets()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let workspace = temp.path().join("workspace");
        let target = workspace.join("tree");
        let moved = temp.path().join("moved");
        fs::create_dir_all(&target)?;
        fs::write(target.join("file"), "original")?;
        let root = Dir::open_ambient_dir(&workspace, cap_std::ambient_authority())?;
        let tree = inspect(&root, OsStr::new("tree"), 0, &mut 0)?;

        fs::rename(&target, &moved)?;
        assert!(remove_directory(&root, &root, &tree).is_err());
        assert_eq!(fs::read_dir(&workspace)?.count(), 0);

        fs::create_dir(&target)?;
        fs::write(target.join("file"), "replacement")?;
        assert!(
            remove_directory(&root, &root, &tree).is_err_and(|error| error.code == "FILE_CONFLICT")
        );
        assert_eq!(fs::read_to_string(target.join("file"))?, "replacement");
        assert_eq!(fs::read_dir(&workspace)?.count(), 1);

        fs::remove_file(target.join("file"))?;
        fs::remove_dir(&target)?;
        symlink(&moved, &target)?;
        assert!(
            remove_directory(&root, &root, &tree)
                .is_err_and(|error| error.code == "FILE_REMOVE_SYMLINK")
        );
        assert_eq!(fs::read_link(&target)?, moved);
        assert_eq!(fs::read_dir(&workspace)?.count(), 1);
        assert_eq!(fs::read_to_string(moved.join("file"))?, "original");
        Ok(())
    }
}
