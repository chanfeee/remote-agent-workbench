use crate::{Checked, Result};
use remote_codex_protocol::Fault;
use rustix::fs::{Access, AtFlags, CWD, accessat};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub fn private(path: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .checked("IO_ERROR", "cannot create private service directory")?;
    let meta =
        fs::symlink_metadata(path).checked("IO_ERROR", "cannot inspect service directory")?;
    if !meta.is_dir()
        || meta.uid() != nix::unistd::geteuid().as_raw()
        || meta.permissions().mode() & 0o077 != 0
    {
        return Err(Fault::new(
            "INSECURE_PATH",
            "service directory must be private and owned by the SSH user",
        ));
    }
    Ok(())
}

pub fn file(path: &Path) -> Result<fs::File> {
    let opened = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path);
    if let Err(error) = &opened
        && error.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(Fault::new("IO_ERROR", "cannot create private file"));
    }
    let meta = fs::symlink_metadata(path).checked("IO_ERROR", "cannot inspect private file")?;
    if !meta.is_file()
        || meta.uid() != nix::unistd::geteuid().as_raw()
        || meta.permissions().mode() & 0o077 != 0
    {
        return Err(Fault::new(
            "INSECURE_PATH",
            "service file must be private, regular and owned by the SSH user",
        ));
    }
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .checked("IO_ERROR", "cannot open private file")
}

pub fn socket(root: &Path) -> Result<PathBuf> {
    let root = root
        .canonicalize()
        .checked("IO_ERROR", "service root does not exist")?;
    let hash = format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()));
    let name = format!("{}.sock", &hash[..24]);
    let runtime = std::env::var_os("XDG_RUNTIME_DIR");
    let directory = socket_dir(runtime.as_deref().map(Path::new), &name);
    private(&directory)?;
    Ok(directory.join(name))
}

fn socket_dir(runtime: Option<&Path>, socket_name: &str) -> PathBuf {
    let uid = nix::unistd::geteuid().as_raw();
    if let Some(runtime) = runtime.filter(|path| path.is_absolute()) {
        let directory = runtime.join("remote-codex");
        // Leave room in the Unix socket address, which is 108 bytes on Linux.
        if directory
            .join(socket_name)
            .as_os_str()
            .as_encoded_bytes()
            .len()
            <= 100
            && fs::metadata(runtime).is_ok_and(|meta| meta.is_dir() && meta.uid() == uid)
            && accessat(
                CWD,
                runtime,
                Access::WRITE_OK | Access::EXEC_OK,
                AtFlags::EACCESS,
            )
            .is_ok()
        {
            return directory;
        }
    }
    PathBuf::from(format!("/tmp/remote-codex-{uid}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOCKET: &str = "0123456789abcdef01234567.sock";

    #[test]
    fn socket_dir_prefers_owned_runtime_directory() -> std::io::Result<()> {
        let runtime = tempfile::tempdir_in("/tmp")?;
        assert_eq!(
            socket_dir(Some(runtime.path()), SOCKET),
            runtime.path().join("remote-codex")
        );
        Ok(())
    }

    #[test]
    fn socket_dir_falls_back_for_missing_or_overlong_runtime() -> std::io::Result<()> {
        let runtime = tempfile::tempdir_in("/tmp")?;
        let missing = runtime.path().join("missing");
        let overlong = runtime.path().join("x".repeat(100));
        fs::create_dir(&overlong)?;
        let fallback = PathBuf::from(format!("/tmp/remote-codex-{}", nix::unistd::geteuid()));
        for candidate in [None, Some(missing.as_path()), Some(overlong.as_path())] {
            assert_eq!(socket_dir(candidate, SOCKET), fallback);
        }
        Ok(())
    }
}
