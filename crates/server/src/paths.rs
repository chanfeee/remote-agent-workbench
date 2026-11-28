use crate::{Checked, Result};
use remote_codex_protocol::Fault;
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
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
    let name = socket_name(root)?;
    let uid = nix::unistd::geteuid();
    let directory = PathBuf::from(format!("/tmp/remote-codex-{uid}"));
    private(&directory)?;
    Ok(directory.join(name))
}

pub fn xdg_runtime_socket(root: &Path) -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    existing_xdg_socket(root, Path::new(&runtime))
}

pub fn host_lock(socket: &Path) -> PathBuf {
    socket.with_extension("lock")
}

pub fn host_transfer_lock(socket: &Path) -> PathBuf {
    socket.with_extension("transfer.lock")
}

pub(crate) fn home_path() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|path| Path::new(path).is_absolute())
        .map(PathBuf::from)
        .ok_or_else(|| Fault::new("REMOTE_HOME", "remote HOME must be an absolute directory"))
}

fn socket_name(root: &Path) -> Result<String> {
    let root = root
        .canonicalize()
        .checked("IO_ERROR", "service root does not exist")?;
    let hash = format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()));
    Ok(format!("{}.sock", &hash[..24]))
}

fn existing_xdg_socket(root: &Path, runtime: &Path) -> Option<PathBuf> {
    if !runtime.is_absolute() {
        return None;
    }
    let socket = runtime.join("remote-codex").join(socket_name(root).ok()?);
    let meta = fs::symlink_metadata(&socket).ok()?;
    (meta.file_type().is_socket() && meta.uid() == nix::unistd::geteuid().as_raw())
        .then_some(socket)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_runtime_socket_detects_an_existing_socket()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::net::UnixListener;

        let root = tempfile::tempdir()?;
        let runtime = tempfile::tempdir_in("/tmp")?;
        let primary = socket(root.path())?;
        let name = primary.file_name().ok_or("missing socket filename")?;
        let directory = runtime.path().join("remote-codex");
        let legacy = directory.join(name);
        assert_eq!(existing_xdg_socket(root.path(), runtime.path()), None);
        fs::create_dir(directory)?;
        let _listener = UnixListener::bind(&legacy)?;
        assert_eq!(
            existing_xdg_socket(root.path(), runtime.path()),
            Some(legacy)
        );
        assert_eq!(
            primary.parent(),
            Some(Path::new(&format!(
                "/tmp/remote-codex-{}",
                nix::unistd::geteuid()
            )))
        );
        Ok(())
    }
}
