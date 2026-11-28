use crate::ssh::INSTALL_LOCK;
use std::{fs, process::Command};

const FIXTURE: &str = include_str!("install_locks.sh");

#[test]
fn installers_fall_back_when_flock_reports_no_locks_available() -> std::io::Result<()> {
    exercise_installers("No locks available", 0)
}

#[test]
fn installers_fall_back_when_flock_is_unsupported() -> std::io::Result<()> {
    exercise_installers("Operation not supported", 0)
}

#[test]
fn installers_return_75_on_silent_flock_contention() -> std::io::Result<()> {
    exercise_installers("", 75)
}

fn exercise_installers(error: &str, expected_status: i32) -> std::io::Result<()> {
    for (fixture, script, lock_dir, target) in [
        (
            "service",
            include_str!("../servers/deploy.sh"),
            "root/locks/service-install.d",
            "root/runtimes/service",
        ),
        (
            "runtime",
            include_str!("../runtime/install.sh"),
            "root/locks/codex-1.2.3.d",
            "root/runtimes/codex/1.2.3-linux-x86_64",
        ),
        (
            "key",
            include_str!("../servers/key.sh"),
            ".ssh/.remote-codex-key.d",
            ".ssh/authorized_keys",
        ),
    ] {
        let home = tempfile::tempdir()?;
        let output = Command::new("/bin/sh")
            .args(["-c", &format!("{FIXTURE}{INSTALL_LOCK}{script}")])
            .env("HOME", home.path())
            .env("RC_TEST_OS", std::env::consts::OS)
            .env("RC_TEST_FIXTURE", fixture)
            .env("RC_TEST_LOCK", home.path().join(lock_dir))
            .env("RC_TEST_FLOCK_ERROR", error)
            .output()?;
        assert_eq!(
            output.status.code(),
            Some(expected_status),
            "{fixture}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(home.path().join("flock-called").is_file(), "{fixture}");
        assert!(!home.path().join(lock_dir).exists(), "{fixture}");
        assert!(!home.path().join("root/incoming").exists(), "{fixture}");

        let installed = if fixture == "service" {
            fs::read_dir(home.path().join(target))?.next().is_some()
        } else {
            home.path().join(target).exists()
        };
        assert_eq!(installed, expected_status == 0, "{fixture}");
        if expected_status == 0 && fixture != "key" {
            let sync_calls = fs::read_to_string(home.path().join("sync-calls"))?;
            assert_eq!(sync_calls.lines().count(), 2, "{fixture}");
        }
    }
    Ok(())
}
