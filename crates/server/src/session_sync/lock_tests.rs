use super::*;
use std::process::Command;

fn lock_owner(host_id: &str, boot_id: &str, pid: i32) -> serde_json::Value {
    serde_json::json!({
        "host_id": host_id,
        "boot_id": boot_id,
        "pid": pid,
        "started_at": 1,
        "lease_id": "fixture-lease",
    })
}

fn install_directory_lock(fixture: &Fixture, owner: &serde_json::Value) -> TestResult {
    let path = std::path::Path::new(&fixture.dir).join(".thread-1.sync.lock.d");
    std::fs::create_dir(&path)?;
    std::fs::write(path.join("owner.json"), serde_json::to_vec(owner)?)?;
    Ok(())
}

fn exited_pid() -> TestResult<i32> {
    let mut child = Command::new("true").spawn()?;
    let pid = child.id() as i32;
    assert!(child.wait()?.success());
    assert!(matches!(
        nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None),
        Err(nix::errno::Errno::ESRCH)
    ));
    Ok(pid)
}

#[test]
fn fallback_lock_reclaims_dead_local_owner_and_publishes() -> TestResult {
    let fixture = Fixture::new()?;
    let dir = disk::root(Some(&fixture.dir))?;
    let paths = disk::Paths::new("thread-1")?;
    let host_id = crate::storage::recovery::host_id()?;
    let boot_id = crate::storage::recovery::boot_id()?;
    install_directory_lock(&fixture, &lock_owner(&host_id, &boot_id, exited_pid()?))?;

    let lock = paths.lock_directory(&dir)?;
    let saved = manifest(b"recovered publish");
    let manifest_bytes = serde_json::to_vec(&saved)?;
    let mut staged = disk::Stage::new(dir.clone())?;
    staged.file.write_all(b"recovered publish")?;
    disk::publish(&dir, &paths, staged, &manifest_bytes, false)?;
    assert_eq!(
        paths
            .manifest(&dir)?
            .ok_or("published manifest is missing")?,
        saved
    );
    drop(lock);
    Ok(())
}

#[test]
fn fallback_lock_reclaims_a_different_same_host_boot() -> TestResult {
    let fixture = Fixture::new()?;
    let dir = disk::root(Some(&fixture.dir))?;
    let paths = disk::Paths::new("thread-1")?;
    let host_id = crate::storage::recovery::host_id()?;
    let boot_id = crate::storage::recovery::boot_id()?;
    if boot_id.is_empty() {
        return Ok(());
    }
    install_directory_lock(
        &fixture,
        &lock_owner(
            &host_id,
            &format!("{boot_id}-previous"),
            nix::unistd::getpid().as_raw(),
        ),
    )?;
    let lock = paths.lock_directory(&dir)?;
    assert!(
        dir.symlink_metadata(".thread-1.sync.lock.d/owner.json")?
            .is_file()
    );
    drop(lock);
    Ok(())
}

#[test]
fn fallback_lock_preserves_a_live_recovery_marker() -> TestResult {
    let fixture = Fixture::new()?;
    let dir = disk::root(Some(&fixture.dir))?;
    let paths = disk::Paths::new("thread-1")?;
    let host = crate::storage::recovery::host_id()?;
    let boot = crate::storage::recovery::boot_id()?;
    let stale = lock_owner(&host, &boot, exited_pid()?);
    let live = serde_json::json!({
        "host_id": host,
        "boot_id": boot,
        "pid": nix::unistd::getpid().as_raw(),
        "started_at": 1,
        "lease_id": "live-recovery",
    });
    install_directory_lock(&fixture, &stale)?;
    let lock_dir = std::path::Path::new(&fixture.dir).join(".thread-1.sync.lock.d");
    let first = lock_dir.join("reclaimer.json");
    let successor = lock_dir.join("reclaimer-1.json");
    for path in [&first, &successor] {
        std::fs::write(path, serde_json::to_vec(&live)?)?;
        let fault = paths
            .lock_directory(&dir)
            .err()
            .ok_or("a live recovery marker should block concurrent reclamation")?;
        assert_eq!(fault.code, "SYNC_BUSY");
        let marker: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
        assert_eq!(marker, live);
        std::fs::write(path, serde_json::to_vec(&stale)?)?;
    }
    let lock = paths.lock_directory(&dir)?;
    assert!(!first.exists());
    assert!(!successor.exists());
    drop(lock);
    Ok(())
}

#[test]
fn fallback_lock_preserves_cross_node_owner_and_reports_diagnostics() -> TestResult {
    let fixture = Fixture::new()?;
    let dir = disk::root(Some(&fixture.dir))?;
    let paths = disk::Paths::new("thread-1")?;
    let pid = nix::unistd::getpid().as_raw();
    install_directory_lock(&fixture, &lock_owner("other-host", "other-boot", pid))?;

    let fault = paths
        .lock_directory(&dir)
        .err()
        .ok_or("cross-node lock should remain busy")?;
    assert_eq!(fault.code, "SYNC_BUSY");
    assert!(fault.message.contains(".thread-1.sync.lock.d"));
    assert!(fault.message.contains("other-host"));
    assert!(fault.message.contains(&format!("pid {pid}")));
    assert!(fault.message.contains("manually removing this directory"));
    assert!(dir.symlink_metadata(".thread-1.sync.lock.d")?.is_dir());
    Ok(())
}

#[test]
fn fallback_lock_preserves_a_live_local_owner() -> TestResult {
    let fixture = Fixture::new()?;
    let dir = disk::root(Some(&fixture.dir))?;
    let paths = disk::Paths::new("thread-1")?;
    let host_id = crate::storage::recovery::host_id()?;
    let boot_id = crate::storage::recovery::boot_id()?;
    let pid = nix::unistd::getpid().as_raw();
    install_directory_lock(&fixture, &lock_owner(&host_id, &boot_id, pid))?;

    let fault = paths
        .lock_directory(&dir)
        .err()
        .ok_or("live local lock should remain busy")?;
    assert_eq!(fault.code, "SYNC_BUSY");
    assert!(fault.message.contains(".thread-1.sync.lock.d"));
    assert!(fault.message.contains(&host_id));
    assert!(fault.message.contains(&format!("pid {pid}")));
    assert!(fault.message.contains("wait for or stop that process"));
    assert!(dir.symlink_metadata(".thread-1.sync.lock.d")?.is_dir());
    Ok(())
}
