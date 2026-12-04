use crate::ssh::SYNC_PATH;
use std::{fs, path::Path, process::Command};

const FIXTURE: &str = include_str!("install_locks.sh");

#[test]
fn package_installers_never_call_flock_global_sync_or_syncfs() -> std::io::Result<()> {
    exercise_package_installers(false, "", "")
}

#[test]
fn package_installers_reuse_the_winner_when_publish_loses_a_race() -> std::io::Result<()> {
    exercise_package_installers(true, "", "")
}

#[test]
fn package_installers_sync_new_hierarchy_entries_on_first_install() -> std::io::Result<()> {
    exercise_package_installers(false, "", "first-install")
}

#[test]
fn package_installers_allow_filesystems_without_scoped_sync() -> std::io::Result<()> {
    exercise_package_installers(false, "", "unsupported")?;
    exercise_package_installers(false, "Operation not supported", "all")
}

#[test]
fn package_installers_fail_on_writeback_errors_before_and_after_publish() -> std::io::Result<()> {
    for (phase, error) in [
        ("file", "No space left on device"),
        ("directory", "Input/output error"),
        ("after", "Input/output error"),
    ] {
        exercise_package_installers(false, error, phase)?;
    }
    Ok(())
}

#[test]
fn service_installer_explains_private_directory_and_checksum_failures() -> std::io::Result<()> {
    let script = include_str!("../servers/deploy.sh");
    for (setup, expected) in [
        (
            "chmod 755 \"$RC_ROOT/runtimes\"",
            "RAW service directory must have mode 700",
        ),
        (
            "printf damaged >> \"$RC_INCOMING\"",
            "RAW service upload checksum verification failed",
        ),
    ] {
        let home = tempfile::tempdir()?;
        let output = fixture_command(home.path(), "service")
            .args(["-c", &format!("{FIXTURE}\n{setup}\n{script}")])
            .env("RC_TEST_TARGET_PARENT", "root/runtimes/service")
            .env("RC_TEST_STAGE_PREFIX", ".stage")
            .output()?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{stderr}");
        assert!(stderr.contains(expected), "{stderr}");
        assert!(output.stdout.is_empty());
        assert!(!home.path().join("sync-calls").exists());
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
        let first_install = phase == "first-install";
        let run = |phase| {
            fixture_command(home.path(), fixture)
                .args(["-c", &format!("{FIXTURE}{SYNC_PATH}{script}")])
                .env("RC_TEST_FLOCK_ERROR", "hang")
                .env(
                    "RC_TEST_FIRST_INSTALL",
                    if first_install { "1" } else { "0" },
                )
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
        if matches!(phase, "file" | "directory" | "after") {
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
        assert!(!home.path().join("syncfs-called").exists(), "{fixture}");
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
        assert_eq!(
            parent.join(&active_stage).is_dir(),
            !first_install,
            "{fixture}"
        );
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
        assert_eq!(
            published,
            usize::from(!matches!(phase, "file" | "directory")),
            "{fixture}"
        );
        if phase == "unsupported" {
            assert!(!home.path().join("sync-calls").exists(), "{fixture}");
            continue;
        }
        let sync_calls = fs::read_to_string(home.path().join("sync-calls"))?;
        let calls: Vec<_> = sync_calls.lines().map(Path::new).collect();
        let calls = if first_install {
            assert_eq!(
                calls[..2],
                [home.path().join("root"), home.path().join("root/runtimes")],
                "{fixture}"
            );
            &calls[2..]
        } else {
            &calls[..]
        };
        if phase == "file" {
            assert_eq!(calls.len(), 1, "{fixture}");
            continue;
        }
        let stage_path = calls[0]
            .strip_prefix(&parent)
            .ok()
            .and_then(|path| path.components().next())
            .ok_or_else(|| std::io::Error::other("missing staged file sync"))?;
        let stage = parent.join(stage_path);
        assert!(
            stage_path
                .as_os_str()
                .to_string_lossy()
                .starts_with(stage_prefix)
        );
        if phase == "directory" {
            assert_ne!(calls[0], calls[1], "{fixture}");
            assert!(
                calls.iter().all(|path| path.starts_with(&stage)),
                "{fixture}"
            );
            continue;
        }
        let staged_files: &[&str] = if fixture == "service" {
            &["remote-codex-server"]
        } else {
            &[
                "bin/codex",
                "bin/codex-code-mode-host",
                "bin",
                "codex-path/rg",
                "codex-path",
                "codex-resources/bwrap",
                "codex-resources",
                ".archive-sha256",
                ".files-sha256",
            ]
        };
        let expected: Vec<_> = staged_files
            .iter()
            .map(|file| stage.join(file))
            .chain([stage.clone(), parent.clone()])
            .collect();
        assert_eq!(calls, expected, "{fixture}");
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
            let retries: Vec<_> = calls.lines().skip(expected.len()).map(Path::new).collect();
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
