use crate::Result;
use remote_codex_protocol::Fault;
use std::path::Path;

/// A rejected protocol cannot identify its service. Bind the kernel peer PID
/// to the supervisor and state directory before considering replacement.
#[cfg(target_os = "linux")]
pub(super) fn verify(root: &Path, pid: i32) -> Result<()> {
    use crate::Checked;
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::PathBuf};
    let process = PathBuf::from(format!("/proc/{pid}"));
    let executable = std::fs::read_link(process.join("exe"))
        .checked("SERVICE_UPDATE", "cannot verify running service executable")?;
    let command = std::fs::read(process.join("cmdline"))
        .checked("SERVICE_UPDATE", "cannot verify running service arguments")?;
    let args: Vec<&[u8]> = command
        .split(|byte| *byte == 0)
        .filter(|arg| !arg.is_empty())
        .collect();
    if executable.file_name() != Some(OsStr::new("remote-codex-server"))
        || args.len() != 4
        || args[1] != b"--state"
        || args[3] != b"serve"
    {
        return Err(Fault::new(
            "SERVICE_UPDATE",
            "socket peer is not a verified execution supervisor",
        ));
    }
    let state = Path::new(OsStr::from_bytes(args[2]));
    let state = if state.is_absolute() {
        state.to_owned()
    } else {
        std::fs::read_link(process.join("cwd"))
            .checked("SERVICE_UPDATE", "cannot verify running service directory")?
            .join(state)
    };
    let state = state.canonicalize().checked(
        "SERVICE_UPDATE",
        "cannot resolve running service state directory",
    )?;
    let expected = root
        .canonicalize()
        .checked("SERVICE_UPDATE", "cannot resolve installation directory")?;
    if state != expected {
        return Err(Fault::new(
            "SERVICE_UPDATE",
            "running service belongs to another installation",
        ));
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub(super) fn verify(_root: &Path, _pid: i32) -> Result<()> {
    Err(Fault::new(
        "SERVICE_UPDATE",
        "automatic service replacement requires Linux process information",
    ))
}

#[cfg(target_os = "linux")]
pub(super) fn has_child_processes(pid: i32) -> bool {
    use std::{fs, io::ErrorKind, os::unix::fs::MetadataExt};

    if let Some(has_children) = task_children(Path::new(&format!("/proc/{pid}/task"))) {
        return has_children;
    }

    let Ok(entries) = fs::read_dir("/proc") else {
        return true;
    };
    let uid = nix::unistd::geteuid().as_raw();
    let parent = format!("PPid:\t{pid}");
    for entry in entries {
        let Ok(entry) = entry else {
            return true;
        };
        if !entry
            .file_name()
            .as_encoded_bytes()
            .iter()
            .all(u8::is_ascii_digit)
        {
            continue;
        }
        match entry.metadata() {
            Ok(metadata) if metadata.uid() == uid => {}
            Ok(_) => continue,
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::NotFound | ErrorKind::PermissionDenied
                ) =>
            {
                continue;
            }
            Err(_) => return true,
        }
        match fs::read(entry.path().join("status")) {
            Ok(status) => {
                if status
                    .split(|&byte| byte == b'\n')
                    .any(|line| line == parent.as_bytes())
                {
                    return true;
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return true,
        }
    }
    false
}

#[cfg(any(target_os = "linux", test))]
fn task_children(task: &Path) -> Option<bool> {
    let mut has_children = None;
    for thread in std::fs::read_dir(task).ok()? {
        let children = std::fs::read(thread.ok()?.path().join("children")).ok()?;
        *has_children.get_or_insert(false) |=
            children.iter().any(|byte| !byte.is_ascii_whitespace());
    }
    has_children
}

#[cfg(not(target_os = "linux"))]
pub(super) fn has_child_processes(_pid: i32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::task_children;
    use std::fs;

    #[test]
    fn task_children_requires_a_readable_list_for_every_thread() -> std::io::Result<()> {
        let task = tempfile::tempdir()?;
        assert_eq!(task_children(task.path()), None);

        let first = task.path().join("1");
        let second = task.path().join("2");
        fs::create_dir(&first)?;
        fs::create_dir(&second)?;
        fs::write(first.join("children"), b"\t\n ")?;
        assert_eq!(task_children(task.path()), None);

        fs::write(second.join("children"), b"")?;
        assert_eq!(task_children(task.path()), Some(false));
        fs::write(second.join("children"), b"3 ")?;
        assert_eq!(task_children(task.path()), Some(true));
        Ok(())
    }
}
