use nix::fcntl::{Flock, FlockArg};
use remote_codex_protocol::{
    CLUSTER_STORAGE_CAPABILITY, Fault, Frame, Hello, IDLE_RETIREMENT_CAPABILITY, ServiceStart,
    VERSION,
};
use remote_codex_server::{installation, paths};
use serde_json::json;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{
    fs::File,
    path::Path,
    process::{ExitStatus, Stdio},
    time::Duration,
};
use tokio::process::{Child, Command};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
const VFS: &str = "REMOTE_CODEX_SQLITE_VFS";

fn private_directory() -> std::io::Result<tempfile::TempDir> {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
}

fn supervisor(binary: impl AsRef<std::ffi::OsStr>, state: &Path) -> Command {
    let mut command = Command::new(binary);
    command.args(["--state"]).arg(state).arg("serve");
    command.stdin(Stdio::null()).kill_on_drop(true);
    command
}

struct Fixture(tempfile::TempDir);
impl Fixture {
    fn build() -> TestResult<Self> {
        let fixture = Self(private_directory()?);
        let result = std::process::Command::new("rustc")
            .arg("--edition=2024")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/supervisor.rs"
            ))
            .arg("-o")
            .arg(fixture.0.path().join("remote-codex-server"))
            .output()?;
        if !result.status.success() {
            return Err(String::from_utf8_lossy(&result.stderr).into_owned().into());
        }
        Ok(fixture)
    }

    async fn spawn(&self, state: &Path, socket: &Path, response: &str) -> TestResult<Child> {
        self.spawn_with_executor(state, socket, response, false)
            .await
    }

    async fn spawn_with_executor(
        &self,
        state: &Path,
        socket: &Path,
        response: &str,
        executor: bool,
    ) -> TestResult<Child> {
        paths::private(state)?;
        let mut child = supervisor(self.0.path().join("remote-codex-server"), state)
            .env("RC_TEST_SOCKET", socket)
            .env("RC_TEST_RESPONSE", response)
            .env("RC_TEST_EXECUTOR", if executor { "1" } else { "0" })
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()?;
        wait_for_socket(socket, &mut child).await?;
        Ok(child)
    }
}

async fn wait_for_socket(socket: &Path, child: &mut Child) -> TestResult {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !socket.exists() {
            if child.try_wait()?.is_some() {
                return Err("supervisor exited before opening its socket".into());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok(())
    })
    .await?
}

fn hello(protocol: u32, id: &str, build: &str, caps: Vec<String>) -> TestResult<String> {
    Ok(serde_json::to_string(&Frame::Result(
        serde_json::to_value(Hello {
            protocol,
            identity: id.into(),
            home: "/tmp".into(),
            user: "fixture".into(),
            hostname: None,
            version: "fixture".into(),
            capabilities: caps,
            build_id: build.into(),
            service_instance: "fixture-instance".into(),
            boot_id: "fixture-boot".into(),
        })?,
    ))?)
}

async fn run_under_dotfile(test: &str) -> TestResult<bool> {
    // Isolate the VFS override from the other service update tests.
    if std::env::var_os(VFS).is_some_and(|vfs| vfs == "unix-dotfile") {
        return Ok(true);
    }
    let status = Command::new(std::env::current_exe()?)
        .args(["--exact", test, "--nocapture"])
        .env(VFS, "unix-dotfile")
        .status()
        .await?;
    assert!(status.success());
    Ok(false)
}

async fn expect_replacement(
    root: &Path,
    socket: &Path,
    build: &str,
    child: &mut Child,
) -> TestResult<(Option<String>, ExitStatus)> {
    // Reap the fixture while replacement waits for its PID to disappear.
    let prepare = async {
        match installation::prepare(root, socket, build).await? {
            installation::Preparation::Start(identity) => Ok(identity),
            _ => Err("supervisor was not replaced".into()),
        }
    };
    let reap = async { Ok(tokio::time::timeout(Duration::from_secs(8), child.wait()).await??) };
    tokio::try_join!(prepare, reap)
}

fn hold_transfer(path: &Path) -> TestResult<Flock<File>> {
    Ok(
        Flock::lock(paths::file(path)?, FlockArg::LockExclusiveNonblock)
            .map_err(|(_, error)| error)?,
    )
}

fn assert_current_protocol(root: &Path) -> TestResult {
    let requests = std::fs::read_to_string(root.join("requests.jsonl"))?;
    assert!(!requests.is_empty());
    for line in requests.lines() {
        let request: serde_json::Value = serde_json::from_str(line)?;
        assert_eq!(request["protocol"], VERSION);
    }
    Ok(())
}

#[tokio::test]
async fn handshake_errors_are_preserved_without_stopping_the_peer() -> TestResult {
    let fixture = Fixture::build()?;
    let fault = serde_json::to_string(&Frame::Error(Fault::new(
        "INVALID_PROFILE",
        "original reason",
    )))?;
    let cases = [
        (fault.as_str(), "INVALID_PROFILE", "original reason"),
        ("closed", "SERVICE_UPDATE", "closed"),
        (r#"{"type":"heartbeat"}"#, "SERVICE_UPDATE", "unexpected"),
        ("timeout", "SERVICE_UPDATE", "did not respond"),
    ];
    for (response, code, message) in cases {
        let root = private_directory()?;
        let socket = paths::socket(root.path())?;
        let mut child = fixture.spawn(root.path(), &socket, response).await?;
        let error = installation::prepare(root.path(), &socket, "expected-build")
            .await
            .err()
            .ok_or("expected handshake failure")?;
        assert_eq!(error.code, code);
        assert!(error.message.contains(message));
        assert!(child.try_wait()?.is_none());
        assert_current_protocol(root.path())?;
        child.kill().await?;
        std::fs::remove_file(socket)?;
    }
    Ok(())
}

#[tokio::test]
async fn readiness_requires_protocol_identity_and_build() -> TestResult {
    let fixture = Fixture::build()?;
    for (protocol, identity, build, succeeds) in [
        (VERSION, "expected-identity", "expected-build", true),
        (VERSION, "other-identity", "expected-build", false),
        (VERSION, "expected-identity", "other-build", false),
        (VERSION + 1, "expected-identity", "expected-build", false),
    ] {
        let root = private_directory()?;
        let socket = paths::socket(root.path())?;
        assert!(!installation::ready(&socket, Some("expected-identity"), "expected-build").await?);
        let response = hello(protocol, identity, build, vec![])?;
        let mut child = fixture.spawn(root.path(), &socket, &response).await?;
        let result =
            installation::ready(&socket, Some("expected-identity"), "expected-build").await;
        if succeeds {
            assert!(result?);
            assert!(matches!(
                installation::prepare(root.path(), &socket, "expected-build").await?,
                installation::Preparation::Ready
            ));
        } else {
            assert!(result.is_err());
        }
        assert!(child.try_wait()?.is_none());
        assert_current_protocol(root.path())?;
        child.kill().await?;
        std::fs::remove_file(socket)?;
    }
    Ok(())
}

#[tokio::test]
async fn ensure_surfaces_the_fault_from_a_failing_serve_startup() -> TestResult {
    let root = private_directory()?;
    let root = root.path();
    legacy_database(
        root,
        SqliteConnectOptions::new().journal_mode(sqlx::sqlite::SqliteJournalMode::Wal),
    )
    .await?
    .close()
    .await?;
    let _legacy = hold_transfer(&root.join("service.lock"))?;
    let log = root.join("service.log");
    paths::file(&log)?;
    let old = format!(
        "{}\nremote-codex-server: stale failure [STORAGE_ERROR]\n",
        "fixture history\n".repeat(600)
    );
    std::fs::write(&log, &old)?;

    let output = Command::new(env!("CARGO_BIN_EXE_remote-codex-server"))
        .arg("--state")
        .arg(root)
        .args(["ensure", "--json"])
        .env(VFS, "unix-dotfile")
        .env_remove("XDG_RUNTIME_DIR")
        .output()
        .await?;
    assert_eq!(output.status.code(), Some(7));
    let ServiceStart::Failed(error) = serde_json::from_slice(&output.stdout)? else {
        return Err("expected ensure to report a startup fault".into());
    };
    assert_eq!(error.code, "SERVICE_UPDATE_BUSY");
    let cause = "another node is still running a legacy service on this shared installation; stop it before upgrading";
    assert_eq!(error.message.lines().next(), Some(cause));
    assert!(error.message.contains("serve: exit status: 7"));
    let contents = std::fs::read_to_string(log)?;
    let new = contents
        .strip_prefix(&old)
        .ok_or("service log history was overwritten")?;
    let logs = root.join("startup-logs");
    let mut attempts = std::fs::read_dir(&logs)?;
    let attempt = attempts.next().ok_or("missing per-attempt log")??.path();
    assert!(attempts.next().is_none());
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(logs)?.permissions().mode() & 0o777, 0o700);
    assert_eq!(
        std::fs::metadata(&attempt)?.permissions().mode() & 0o777,
        0o600
    );
    let location = format!("Startup log on the SSH host: {attempt:?}.");
    assert!(error.message.contains(&location));
    assert!(new.contains(&location));
    let attempt_contents = std::fs::read_to_string(attempt)?;
    let record = attempt_contents
        .lines()
        .find_map(|line| line.strip_prefix("remote-codex-server startup "))
        .and_then(|line| line.split_once(": "))
        .ok_or("service child did not append its startup fault")?;
    uuid::Uuid::parse_str(record.0)?;
    let logged: Fault = serde_json::from_str(record.1)?;
    assert_eq!(logged.code, error.code);
    assert_eq!(logged.message, cause);
    std::fs::remove_file(paths::host_lock(&paths::socket(root)?))?;
    Ok(())
}

#[tokio::test]
async fn idle_wal_service_is_replaced_under_dotfile() -> TestResult {
    use remote_codex_server::storage::Store;

    if !run_under_dotfile("idle_wal_service_is_replaced_under_dotfile").await? {
        return Ok(());
    }

    let root = private_directory()?;
    let socket = paths::socket(root.path())?;
    // Start the supervisor with the legacy SQLite configuration and keep it
    // running with its WAL connection open during replacement.
    let mut old = supervisor(env!("CARGO_BIN_EXE_remote-codex-server"), root.path())
        .env_remove(VFS)
        .env("HOME", root.path())
        .env("USER", "fixture")
        .spawn()?;
    wait_for_socket(&socket, &mut old).await?;

    let options = SqliteConnectOptions::new().filename(root.path().join("execution.sqlite3"));
    let mut db = SqliteConnection::connect_with(&options).await?;
    let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(&mut db)
        .await?;
    assert_eq!(mode, "wal");
    let identity: String = sqlx::query_scalar("SELECT id FROM identity")
        .fetch_one(&mut db)
        .await?;
    sqlx::raw_sql(
        "INSERT INTO execution_channels(id,profile,revision,state,service_instance,boot_id)
         VALUES('other-channel','profile',1,'running','other-instance','other-boot'),
               ('lost-channel','profile',1,'lost','','');
         INSERT INTO jobs(id,process_id,kind,profile,channel,cwd,state) VALUES
         ('other-job','1','command','profile','other-channel','/tmp','running'),
         ('orphan-job','2','command','profile','missing-channel','/tmp','starting'),
         ('lost-job','3','command','profile','lost-channel','/tmp','running');",
    )
    .execute(&mut db)
    .await?;

    let log_unavailable = || Err(Fault::new("FIXTURE_NO_LOG", "no private log available"));
    let installation::Preparation::Waiting(activity) = installation::prepare_with_startup_check(
        root.path(),
        &socket,
        "replacement-build",
        log_unavailable,
    )
    .await?
    else {
        return Err("a starting job without a live channel must block replacement".into());
    };
    assert_eq!(
        (activity.channels, activity.jobs, activity.transfers),
        (0, 1, 0)
    );
    sqlx::query("DELETE FROM jobs WHERE id='orphan-job'")
        .execute(&mut db)
        .await?;
    db.close().await?;

    let rejected = installation::prepare_with_startup_check(
        root.path(),
        &socket,
        "replacement-build",
        log_unavailable,
    )
    .await;
    assert!(matches!(rejected, Err(error) if error.code == "FIXTURE_NO_LOG"));
    use sha2::{Digest, Sha256};
    let old_build = format!(
        "{:x}",
        Sha256::digest(std::fs::read(env!("CARGO_BIN_EXE_remote-codex-server"))?)
    );
    assert!(matches!(
        installation::prepare_with_startup_check(root.path(), &socket, &old_build, log_unavailable)
            .await?,
        installation::Preparation::Ready
    ));
    assert!(old.try_wait()?.is_none());

    let (preserved, exit) =
        expect_replacement(root.path(), &socket, "replacement-build", &mut old).await?;
    assert_eq!(preserved.as_deref(), Some(identity.as_str()));
    assert!(exit.success());

    let store = Store::open(root.path()).await?;
    assert_eq!(store.identity, identity);
    let mut db =
        SqliteConnection::connect_with(&options.vfs("unix-dotfile").read_only(true)).await?;
    let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(&mut db)
        .await?;
    assert_eq!(mode, "delete");
    assert_eq!(store.job("profile", "other-job").await?.state, "running");
    Ok(())
}

async fn legacy_database(
    root: &Path,
    options: SqliteConnectOptions,
) -> TestResult<SqliteConnection> {
    let path = root.join("execution.sqlite3");
    paths::file(&path)?;
    let mut db = SqliteConnection::connect_with(&options.filename(path)).await?;
    sqlx::raw_sql(include_str!("../src/storage/schema.sql"))
        .execute(&mut db)
        .await?;
    sqlx::raw_sql("INSERT INTO identity VALUES(1,'preserved-identity'); PRAGMA application_id=1380143958; PRAGMA user_version=2;")
        .execute(&mut db).await?;
    sqlx::query("INSERT INTO operations(id,digest,result) VALUES('completed','digest',?)")
        .bind(json!({"preserved":true}).to_string())
        .execute(&mut db)
        .await?;
    Ok(db)
}

#[tokio::test]
async fn cluster_service_updates_under_dotfile() -> TestResult {
    if !run_under_dotfile("cluster_service_updates_under_dotfile").await? {
        return Ok(());
    }
    let fixture = Fixture::build()?;
    for current in [false, true] {
        let root = private_directory()?;
        let root = root.path();
        let socket = paths::socket(root)?;
        let log = root.join("requests.jsonl");
        let mut db = legacy_database(root, SqliteConnectOptions::new().vfs("unix-dotfile")).await?;
        sqlx::query(
            "INSERT INTO execution_channels(id,profile,revision,state,service_instance)
             VALUES('active','profile',1,'running','fixture-instance')",
        )
        .execute(&mut db)
        .await?;
        let capabilities = if current {
            sqlx::query("INSERT INTO jobs(id,process_id,kind,profile,channel,cwd,state)
                         VALUES('orphan','1','command','profile','missing-channel','/tmp','starting')")
                .execute(&mut db).await?;
            vec![
                CLUSTER_STORAGE_CAPABILITY.into(),
                IDLE_RETIREMENT_CAPABILITY.into(),
            ]
        } else {
            vec![]
        };
        let response = hello(VERSION, "preserved-identity", "old-build", capabilities)?;
        let mut child = fixture
            .spawn_with_executor(root, &socket, &response, !current)
            .await?;
        if current {
            let installation::Preparation::Waiting(activity) =
                installation::prepare(root, &socket, "new-build").await?
            else {
                return Err("active current service must defer replacement".into());
            };
            assert_eq!(
                (activity.channels, activity.jobs, activity.transfers),
                (1, 1, 0)
            );
            sqlx::query("DELETE FROM jobs WHERE id='orphan'")
                .execute(&mut db)
                .await?;
            std::fs::remove_file(&log)?;
        } else {
            {
                let _transfer = hold_transfer(&paths::host_transfer_lock(&socket))?;
                assert_cluster_replacement_busy(root, &socket).await?;
            }
            sqlx::query("INSERT INTO operations(id,digest) VALUES('active/operation','digest')")
                .execute(&mut db)
                .await?;
            assert_cluster_replacement_busy(root, &socket).await?;
            sqlx::query("UPDATE operations SET result='{}' WHERE id='active/operation'")
                .execute(&mut db)
                .await?;
        }
        assert!(child.try_wait()?.is_none());

        let retire = async {
            if current {
                while !log.exists()
                    || !std::fs::read_to_string(&log)?.contains(r#""method":"prepare_update""#)
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                // Cluster dotlock contention can delay retirement beyond the local budget.
                tokio::time::sleep(Duration::from_millis(2250)).await;
                sqlx::query("UPDATE execution_channels SET state='lost' WHERE id='active'")
                    .execute(&mut db)
                    .await?;
            }
            Ok(())
        };
        let ((identity, _), ()) = tokio::try_join!(
            expect_replacement(root, &socket, "new-build", &mut child),
            retire,
        )?;
        assert_eq!(identity.as_deref(), Some("preserved-identity"));
        std::fs::remove_file(socket)?;
    }
    Ok(())
}

async fn assert_cluster_replacement_busy(root: &Path, socket: &Path) -> TestResult {
    let result = installation::prepare(root, socket, "new-build").await;
    assert!(matches!(result, Err(error) if error.code == "SERVICE_UPDATE_BUSY"));
    Ok(())
}

#[path = "service_update/fence.rs"]
mod fence;

#[cfg(target_os = "linux")]
#[path = "service_update/legacy.rs"]
mod legacy;
