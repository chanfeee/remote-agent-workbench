use crate::ssh::INSTALL_LOCK;
use std::{fs, path::Path, process::Command};

const FIXTURE: &str = include_str!("install_locks.sh");

#[test]
fn key_install_falls_back_when_flock_reports_no_locks_available() -> std::io::Result<()> {
    exercise_key_install("No locks available", 0)
}

#[test]
fn key_install_falls_back_when_flock_is_unsupported() -> std::io::Result<()> {
    exercise_key_install("Operation not supported", 0)
}

#[test]
fn key_install_returns_75_on_silent_flock_contention() -> std::io::Result<()> {
    exercise_key_install("", 75)
}

fn exercise_key_install(error: &str, expected_status: i32) -> std::io::Result<()> {
    let home = tempfile::tempdir()?;
    let lock_dir = home.path().join(".ssh/.remote-codex-key.d");
    let script = include_str!("../servers/key.sh");
    let output = fixture_command(home.path(), "key")
        .args(["-c", &format!("{FIXTURE}{INSTALL_LOCK}{script}")])
        .env("RC_TEST_LOCK", &lock_dir)
        .env("RC_TEST_FLOCK_ERROR", error)
        .output()?;
    assert_eq!(
        output.status.code(),
        Some(expected_status),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(home.path().join("flock-called").is_file());
    assert!(!lock_dir.exists());
    assert_eq!(
        home.path().join(".ssh/authorized_keys").exists(),
        expected_status == 0
    );
    Ok(())
}

#[test]
fn package_installers_never_call_flock_or_global_sync() -> std::io::Result<()> {
    exercise_package_installers("hang", false)
}

#[test]
fn package_installers_reuse_the_winner_when_publish_loses_a_race() -> std::io::Result<()> {
    exercise_package_installers("", true)
}

fn exercise_package_installers(flock_error: &str, race: bool) -> std::io::Result<()> {
    for (fixture, script, target_parent, stage_prefix, expected_output) in [
        (
            "service",
            include_str!("../servers/deploy.sh"),
            "root/runtimes/service",
            ".stage",
            "REMOTE_CODEX_SERVICE_INSTALLED_V1",
        ),
        (
            "runtime",
            include_str!("../runtime/install.sh"),
            "root/runtimes/codex",
            ".staging-1.2.3",
            if race {
                "REMOTE_CODEX_RUNTIME_REUSED_V1"
            } else {
                "REMOTE_CODEX_RUNTIME_READY_V1"
            },
        ),
    ] {
        let home = tempfile::tempdir()?;
        let output = fixture_command(home.path(), fixture)
            .args(["-c", &format!("{FIXTURE}{script}")])
            .env("RC_TEST_FLOCK_ERROR", flock_error)
            .env("RC_TEST_RACE", if race { "1" } else { "0" })
            .env("RC_TEST_STAGE_PREFIX", stage_prefix)
            .env("RC_TEST_TARGET_PARENT", target_parent)
            .output()?;
        assert!(
            output.status.success(),
            "{fixture}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            expected_output,
            "{fixture}"
        );
        assert!(!home.path().join("flock-called").exists(), "{fixture}");
        assert!(!home.path().join("global-sync-called").exists(), "{fixture}");
        assert!(!home.path().join("root/locks").exists(), "{fixture}");
        assert!(!home.path().join("root/incoming").exists(), "{fixture}");
        assert_eq!(home.path().join("race-published").exists(), race, "{fixture}");
        let target_parent = home.path().join(target_parent);
        assert!(
            target_parent.join(format!("{stage_prefix}-active")).is_dir(),
            "{fixture}"
        );
        assert!(
            !target_parent.join(format!("{stage_prefix}-abandoned")).exists(),
            "{fixture}"
        );
        assert_eq!(fs::read_dir(target_parent)?.count(), 2, "{fixture}");
        let sync_calls = fs::read_to_string(home.path().join("sync-calls"))?;
        assert_eq!(
            sync_calls.lines().count(),
            if race { 1 } else { 2 },
            "{fixture}"
        );
    }
    Ok(())
}

fn fixture_command(home: &Path, fixture: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command
        .env("HOME", home)
        .env("RC_TEST_OS", std::env::consts::OS)
        .env("RC_TEST_FIXTURE", fixture);
    command
}
