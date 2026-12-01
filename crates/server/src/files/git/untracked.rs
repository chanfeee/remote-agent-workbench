use super::{check_exit, command, run};
use crate::{Checked, Result, files::io};
use cap_std::fs::{Dir, PermissionsExt};
use remote_codex_protocol::{Fault, MAX_TEXT_FILE};
use std::{
    fs::{self, Permissions},
    io::{Read, copy},
    os::unix::fs::{PermissionsExt as _, symlink},
    path::{Path, PathBuf},
};

pub(super) fn contains(workspace: &Path, path: &str) -> Result<bool> {
    let Some(output) = run(
        command(workspace).args([
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            path,
        ]),
        0,
        path.len() + 1,
    )?
    else {
        return Ok(false);
    };
    check_exit(&output)?;
    Ok(output.status.is_some() && output.bytes.strip_suffix(&[0]) == Some(path.as_bytes()))
}

// Git's no-index path reads are not confined by pathspecs. Feed Git a private
// copy of the authorized file (or the link itself) so it never follows paths in the worktree.
pub(super) fn snapshot(root: &Dir, path: &Path) -> Result<tempfile::TempDir> {
    let name = path.file_name().ok_or_else(unavailable)?;
    let parent = path.parent().ok_or_else(unavailable)?;
    let mut dir = root.try_clone().map_err(|_| unavailable())?;
    for component in parent.components() {
        dir = io::open_dir_nofollow(&dir, component.as_os_str()).map_err(|_| unavailable())?;
    }
    let meta = dir.symlink_metadata(name).map_err(|_| unavailable())?;
    let stage = tempfile::tempdir().checked("FILE_GIT", "Cannot prepare an untracked Git diff.")?;
    let dest: PathBuf = stage.path().join(path);
    fs::create_dir_all(stage.path().join(parent))
        .checked("FILE_GIT", "Cannot prepare an untracked Git diff.")?;
    if meta.is_symlink() {
        let target = dir.read_link_contents(name).map_err(|_| unavailable())?;
        symlink(target, dest).checked("FILE_GIT", "Cannot prepare an untracked Git diff.")?;
    } else if meta.is_file() {
        let mut source = io::open_file_nofollow(&dir, name).map_err(|_| unavailable())?;
        let before = io::stamp(&source)?;
        let mut file =
            fs::File::create(dest).checked("FILE_GIT", "Cannot prepare an untracked Git diff.")?;
        let copied = copy(
            &mut source.by_ref().take(MAX_TEXT_FILE as u64 + 1),
            &mut file,
        )
        .checked("FILE_GIT", "Cannot prepare an untracked Git diff.")?;
        if copied > MAX_TEXT_FILE as u64 || io::stamp(&source)? != before {
            return Err(Fault::new(
                "FILE_GIT",
                "The untracked file changed. Refresh Git status and retry.",
            ));
        }
        file.set_permissions(Permissions::from_mode(
            0o600 | (meta.permissions().mode() & 0o100),
        ))
        .checked("FILE_GIT", "Cannot prepare an untracked Git diff.")?;
    } else {
        return Err(unavailable());
    }
    Ok(stage)
}

fn unavailable() -> Fault {
    Fault::new("FILE_GIT", "Cannot open this untracked Git file.")
}
