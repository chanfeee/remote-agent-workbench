use crate::ssh::{INSTALL_LOCK, SYNC_PATH};
use std::{fs, path::Path, process::Command};

const FIXTURE: &str = include_str!("install_locks.sh");

#[test]
fn key_install_uses_a_directory_lock_even_when_flock_hangs_or_fails() -> std::io::Result<()> {
    for flock_error in ["hang", "No locks available"] {
        exercise_key_install(flock_error, false)?;
    }
    Ok(())
}

#[test]
fn key_install_returns_75_on_directory_lock_contention() -> std::io::Result<()> {
    exercise_key_install("hang", true)
}

fn exercise_key_install(error: &str, contention: bool) -> std::io::Result<()> {
    let home = tempfile::tempdir()?;
    let lock_dir = home.path().join(".ssh/.remote-codex-key.d");
    let keys = home.path().join(".ssh/authorized_keys");
    let original = "ssh-ed25519 original-fixture\n";
    if contention {
        fs::create_dir_all(&lock_dir)?;
        fs::write(&keys, original)?;
    }
    let script = include_str!("../servers/key.sh");
    let output = fixture_command(home.path(), "key")
        .args(["-c", &format!("{FIXTURE}{INSTALL_LOCK}{script}")])
        .env("RC_TEST_LOCK", &lock_dir)
        .env("RC_TEST_FLOCK_ERROR", error)
        .output()?;
    assert_eq!(
        output.status.code(),
        Some(if contention { 75 } else { 0 }),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!home.path().join("flock-called").exists());
    assert_eq!(lock_dir.is_dir(), contention);
    assert_eq!(
        fs::read_to_string(keys)?,
        if contention {
            original
        } else {
            "\nssh-ed25519 fixture\n"
        }
    );
    Ok(())
}

#[test]
fn package_installers_never_call_flock_or_global_sync() -> std::io::Result<()> {
    exercise_package_installers(false, "invalid option", "all")
}

#[test]
fn package_installers_reuse_the_winner_when_publish_loses_a_race() -> std::io::Result<()> {
    exercise_package_installers(true, "", "")
}

#[test]
fn package_installers_allow_filesystems_without_scoped_sync() -> std::io::Result<()> {
    exercise_package_installers(false, "Operation not supported", "all")
}

#[test]
fn package_installers_fail_on_writeback_errors_before_and_after_publish() -> std::io::Result<()> {
    for phase in ["before", "after"] {
        exercise_package_installers(false, "Input/output error", phase)?;
    }
    Ok(())
}

fn exercise_package_installers(race: bool, sync_error: &str, phase: &str) -> std::io::Result<()> {
    for (fixture, script, target_parent, stage_prefix, success_marker) in [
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
        let home = tempfile::Builder::new()
            .prefix("Not supported ")
            .tempdir()?;
        let run = |phase| {
            fixture_command(home.path(), fixture)
                .args(["-c", &format!("{FIXTURE}{SYNC_PATH}{script}")])
                .env("RC_TEST_FLOCK_ERROR", "hang")
                .env("RC_TEST_RACE", if race { "1" } else { "0" })
                .env("RC_TEST_STAGE_PREFIX", stage_prefix)
                .env("RC_TEST_TARGET_PARENT", target_parent)
                .env("RC_TEST_SYNC_ERROR", sync_error)
                .env("RC_TEST_SYNC_FAIL_AT", phase)
                .output()
        };
        let output = run(phase)?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if matches!(phase, "before" | "after") {
            assert_eq!(output.status.code(), Some(1), "{fixture}: {stderr}");
            assert!(stdout.trim().is_empty(), "{fixture}: {stdout}");
            assert!(stderr.contains(sync_error), "{fixture}: {stderr}");
            assert!(stderr.contains("Not supported "), "{fixture}: {stderr}");
        } else {
            assert!(output.status.success(), "{fixture}: {stderr}");
            assert_eq!(stdout.trim(), success_marker, "{fixture}");
        }
        assert!(!home.path().join("flock-called").exists(), "{fixture}");
        assert!(
            !home.path().join("global-sync-called").exists(),
            "{fixture}"
        );
        assert!(!home.path().join("root/locks").exists(), "{fixture}");
        assert!(!home.path().join("root/incoming").exists(), "{fixture}");
        assert!(
            !home.path().join("root/.hashes-fixture").exists(),
            "{fixture}"
        );
        assert_eq!(
            home.path().join("race-published").exists(),
            race,
            "{fixture}"
        );
        let parent = home.path().join(target_parent);
        let active_stage = format!("{stage_prefix}-active");
        assert!(parent.join(&active_stage).is_dir(), "{fixture}");
        let mut published = 0;
        for entry in fs::read_dir(&parent)? {
            let name = entry?.file_name();
            if name != active_stage.as_str() {
                assert!(
                    !name.to_string_lossy().starts_with(stage_prefix),
                    "{fixture}: {name:?}"
                );
                published += 1;
            }
        }
        assert_eq!(published, usize::from(phase != "before"), "{fixture}");
        let sync_calls = fs::read_to_string(home.path().join("sync-calls"))?;
        assert_eq!(
            sync_calls.lines().count(),
            if phase == "before" { 1 } else { 2 },
            "{fixture}"
        );
        if phase == "after" {
            let failed = run("after")?;
            assert_eq!(failed.status.code(), Some(1), "{fixture}");
            assert!(failed.stdout.is_empty(), "{fixture}");
            assert!(String::from_utf8_lossy(&failed.stderr).contains(sync_error));
            let recovered = run("")?;
            assert!(
                recovered.status.success(),
                "{fixture}: {:?}",
                recovered.stderr
            );
            let reused = if fixture == "runtime" {
                "REMOTE_CODEX_RUNTIME_REUSED_V1"
            } else {
                success_marker
            };
            assert_eq!(String::from_utf8_lossy(&recovered.stdout).trim(), reused);
            let calls = fs::read_to_string(home.path().join("sync-calls"))?;
            let retries: Vec<_> = calls.lines().skip(2).map(Path::new).collect();
            assert_eq!(retries, [parent.as_path(), parent.as_path()]);
        }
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
