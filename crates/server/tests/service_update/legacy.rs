use super::*;

#[tokio::test]
async fn idle_legacy_service_is_replaced_without_protocol_downgrade() -> TestResult {
    use sha2::{Digest, Sha256};
    let fixture = Fixture::build()?;
    let root = private_directory()?;
    let socket = paths::socket(root.path())?;
    let mut db = legacy_database(root.path(), SqliteConnectOptions::new()).await?;
    let rejected = serde_json::to_string(&Frame::Error(Fault::new(
        "PROTOCOL_MISMATCH",
        "old service",
    )))?;
    let mut old = fixture.spawn(root.path(), &socket, &rejected).await?;
    let binary = env!("CARGO_BIN_EXE_remote-codex-server");
    let build = format!("{:x}", Sha256::digest(std::fs::read(binary)?));
    let (identity, _) = expect_replacement(root.path(), &socket, &build, &mut old).await?;
    assert_eq!(identity.as_deref(), Some("preserved-identity"));
    let mut new = supervisor(binary, root.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if installation::ready(&socket, identity.as_deref(), &build).await? {
                break;
            }
            if new.try_wait()?.is_some() {
                return Err("replacement exited".into());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    })
    .await??;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("PRAGMA user_version")
            .fetch_one(&mut db)
            .await?,
        3
    );
    let evidence: String = sqlx::query_scalar("SELECT result FROM operations WHERE id='completed'")
        .fetch_one(&mut db)
        .await?;
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&evidence)?,
        json!({"preserved":true})
    );
    assert_current_protocol(root.path())?;
    new.kill().await?;
    std::fs::remove_file(socket)?;
    Ok(())
}

#[tokio::test]
async fn unsafe_or_busy_legacy_installations_are_not_stopped() -> TestResult {
    let fixture = Fixture::build()?;
    let rejected = serde_json::to_string(&Frame::Error(Fault::new(
        "PROTOCOL_MISMATCH",
        "old service",
    )))?;
    for case in ["channel", "job", "transfer", "schema", "other-root"] {
        let root = private_directory()?;
        let other = private_directory()?;
        let socket = paths::socket(root.path())?;
        let mut db = legacy_database(root.path(), SqliteConnectOptions::new()).await?;
        let setup = match case {
            "channel" => Some(
                "INSERT INTO execution_channels(id,profile,revision,state) VALUES('active','profile',7,'running')",
            ),
            "job" => Some(
                "INSERT INTO jobs(id,process_id,kind,profile,channel,cwd,state) VALUES('active','1','command','profile','channel','/tmp','running')",
            ),
            "schema" => Some("PRAGMA user_version=99"),
            _ => None,
        };
        if let Some(setup) = setup {
            sqlx::query(setup).execute(&mut db).await?;
        }
        let _transfer = (case == "transfer")
            .then(|| hold_transfer(&root.path().join("transfer.lock")))
            .transpose()?;
        let state = if case == "other-root" {
            other.path()
        } else {
            root.path()
        };
        let mut child = fixture.spawn(state, &socket, &rejected).await?;
        let error = installation::prepare(root.path(), &socket, "expected-build")
            .await
            .err()
            .ok_or("expected rejected update")?;
        let expected = match case {
            "schema" => "UNSUPPORTED_SCHEMA",
            "other-root" => "SERVICE_UPDATE",
            _ => "SERVICE_UPDATE_BUSY",
        };
        assert_eq!(error.code, expected, "{case}: {}", error.message);
        assert!(child.try_wait()?.is_none());
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT id FROM identity")
                .fetch_one(&mut db)
                .await?,
            "preserved-identity"
        );
        if matches!(case, "channel" | "job") {
            let query = if case == "channel" {
                "SELECT state FROM execution_channels WHERE id='active'"
            } else {
                "SELECT state FROM jobs WHERE id='active'"
            };
            let state: String = sqlx::query_scalar(query).fetch_one(&mut db).await?;
            assert_eq!(state, "running");
        }
        assert_current_protocol(state)?;
        child.kill().await?;
        std::fs::remove_file(socket)?;
    }
    Ok(())
}
