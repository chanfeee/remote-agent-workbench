use super::{Store, execution::ledger_error};
use crate::{Checked, Result};
use remote_codex_protocol::{ExecutionStatus, Fault};
use sqlx::SqliteConnection;

pub(super) fn boot_id() -> Result<String> {
    #[cfg(target_os = "linux")]
    {
        let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .checked("BOOT_ID", "cannot identify host boot")?;
        uuid::Uuid::parse_str(id.trim())
            .map_err(|_| Fault::new("BOOT_ID", "invalid host boot identity"))?;
        Ok(id.trim().into())
    }
    #[cfg(not(target_os = "linux"))]
    Ok(String::new())
}

pub(super) fn host_id() -> Result<String> {
    let hostname = nix::unistd::gethostname().checked("HOST_ID", "cannot identify host name")?;
    let hostname = hostname.to_string_lossy();
    let hostname = hostname.trim();
    #[cfg(target_os = "linux")]
    {
        use nix::{errno::Errno, sys::statfs::statfs};
        const TMPFS_MAGIC: u32 = 0x0102_1994;
        const RAMFS_MAGIC: u32 = 0x8584_58f6;
        const MACHINE_ID: &str = "/etc/machine-id";
        match statfs(MACHINE_ID) {
            Ok(stats) if !matches!(stats.filesystem_type().0 as u32, TMPFS_MAGIC | RAMFS_MAGIC) => {
                let machine_id = std::fs::read_to_string(MACHINE_ID)
                    .checked("HOST_ID", "cannot read machine identity")?;
                match (hostname, machine_id.trim()) {
                    ("", id) => return Ok(id.into()),
                    (_, "") => {}
                    (host, id) => return Ok(format!("{host}:{id}")),
                }
            }
            Ok(_) | Err(Errno::ENOENT) => {}
            Err(error) => {
                return Err(error).checked("HOST_ID", "cannot inspect machine identity filesystem");
            }
        }
    }
    Ok(hostname.into())
}

pub(super) async fn reconcile(
    db: &mut SqliteConnection,
    boot_id: &str,
    host_id: &str,
) -> Result<()> {
    let has_host_id: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pragma_table_info('execution_channels') WHERE name='host_id'",
    )
    .fetch_one(&mut *db)
    .await
    .checked(
        "STORAGE_ERROR",
        "cannot inspect execution host identity column",
    )?;
    if has_host_id == 0 {
        sqlx::query("ALTER TABLE execution_channels ADD COLUMN host_id TEXT NOT NULL DEFAULT ''")
            .execute(&mut *db)
            .await
            .checked("STORAGE_ERROR", "cannot add execution host identity column")?;
    }
    // A shared database can contain live channels owned by other nodes.
    sqlx::query(
        "UPDATE execution_channels SET state='lost',
         lost_reason=CASE WHEN boot_id<>'' AND ?1<>'' AND boot_id<>?1
                          THEN 'host_restarted' ELSE 'service_restarted' END
         WHERE state='running'
           AND (
               (boot_id='' AND host_id='')
               OR (?2<>'' AND host_id=?2)
               OR (boot_id=?1 AND (host_id='' OR ?2='' OR host_id=?2))
           )",
    )
    .bind(boot_id)
    .bind(host_id)
    .execute(&mut *db)
    .await
    .checked("STORAGE_ERROR", "cannot reconcile executors")?;
    sqlx::query(
        "UPDATE jobs SET state='unknown' WHERE state IN ('starting','running')
         AND NOT EXISTS (SELECT 1 FROM execution_channels WHERE id=jobs.channel AND state='running')",
    )
    .execute(db)
    .await
    .checked("STORAGE_ERROR", "cannot reconcile jobs")?;
    Ok(())
}

impl Store {
    pub async fn inspect_execution(&self, profile: &str, channel: &str) -> Result<ExecutionStatus> {
        let row = sqlx::query_as::<_, (String, String, String, String, Option<String>, i64)>(
            "SELECT service_instance,boot_id,host_id,state,lost_reason,replay_floor FROM execution_channels WHERE id=? AND profile=?")
            .bind(channel).bind(profile).fetch_optional(&self.pool).await
            .map_err(|error| ledger_error("cannot inspect execution recovery", error))?;
        let (service_instance, boot_id, host_id, mut state, mut reason, replay_floor) = row
            .ok_or_else(|| {
                Fault::new(
                    "EXECUTION_NOT_FOUND",
                    "execution does not belong to this profile",
                )
            })?;
        if state == "running" && service_instance != self.instance {
            let (status, cause) =
                if !host_id.is_empty() && !self.host_id.is_empty() && host_id != self.host_id {
                    ("other_node", "other_node")
                } else if !boot_id.is_empty() && !self.boot_id.is_empty() && boot_id != self.boot_id
                {
                    ("lost", "host_restarted")
                } else {
                    ("lost", "service_restarted")
                };
            state = status.into();
            reason = Some(cause.into());
        }
        let unknown_operations = sqlx::query_scalar(
            "SELECT count(*) FROM operations WHERE substr(id,1,instr(id,'/')-1)=? AND result IS NULL",
        )
        .bind(channel)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| ledger_error("cannot inspect operation outcomes", error))?;
        let evidence_available = reason.as_deref() != Some("evidence_expired");
        Ok(ExecutionStatus {
            channel: channel.into(),
            service_instance,
            boot_id,
            state,
            reason,
            replay_floor,
            unknown_operations,
            evidence_available,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::sqlite_options_for_fs;
    use serde_json::json;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    async fn start_job(store: &Store, channel: &str) -> Result<String> {
        store.create_channel(channel, "owner", 1).await?;
        let job = store
            .record_job(
                "owner",
                channel,
                &json!({"processId":"process","cwd":"file:///workspace"}),
                "command",
            )
            .await?;
        store.set_job_state(&job, "running", None).await?;
        Ok(job)
    }

    #[tokio::test]
    async fn shared_boot_preserves_peer_work_and_reconciles_local_restarts() -> TestResult {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let options = sqlite_options_for_fs(false);
        let first = Store::open_with_options(
            root,
            options.clone(),
            false,
            "boot-one".into(),
            "node-one".into(),
        )
        .await?;
        let first_job = start_job(&first, "first-channel").await?;
        let second = Store::open_with_options(
            root,
            options.clone(),
            false,
            "boot-one".into(),
            "node-two".into(),
        )
        .await?;
        assert_eq!(first.identity, second.identity);
        assert_ne!(first.instance, second.instance);
        let remote = second.inspect_execution("owner", "first-channel").await?;
        assert_eq!(remote.state, "other_node");
        assert_eq!(remote.reason.as_deref(), Some("other_node"));
        let active = first.inspect_execution("owner", "first-channel").await?;
        assert_eq!(active.state, "running");
        assert_eq!(active.reason, None);
        assert_eq!(second.job("owner", &first_job).await?.state, "running");
        let peer_job = start_job(&second, "peer-channel").await?;

        let mut local = first;
        let mut channel = "first-channel";
        let mut job = first_job;
        for (boot, reason) in [
            ("boot-one", "service_restarted"),
            ("boot-two", "host_restarted"),
        ] {
            local.pool.close().await;
            local = Store::open_with_options(
                root,
                options.clone(),
                false,
                boot.into(),
                "node-one".into(),
            )
            .await?;
            let lost = second.inspect_execution("owner", channel).await?;
            assert_eq!(lost.state, "lost");
            assert_eq!(lost.reason.as_deref(), Some(reason));
            assert_eq!(local.job("owner", &job).await?.state, "unknown");
            let peer = local.inspect_execution("owner", "peer-channel").await?;
            assert_eq!(peer.state, "other_node");
            assert_eq!(peer.reason.as_deref(), Some("other_node"));
            assert_eq!(
                second
                    .inspect_execution("owner", "peer-channel")
                    .await?
                    .state,
                "running"
            );
            assert_eq!(local.job("owner", &peer_job).await?.state, "running");

            if boot == "boot-one" {
                channel = "after-restart";
                job = start_job(&local, channel).await?;
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn schema_three_without_host_id_upgrades_in_place() -> TestResult {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let options = sqlite_options_for_fs(false);
        let initial = Store::open_with_options(
            root,
            options.clone(),
            false,
            "boot-one".into(),
            "node-one".into(),
        )
        .await?;
        initial.create_channel("existing", "owner", 1).await?;
        sqlx::query("ALTER TABLE execution_channels DROP COLUMN host_id")
            .execute(&initial.pool)
            .await?;
        initial.pool.close().await;

        let migrated =
            Store::open_with_options(root, options, false, "boot-one".into(), "node-one".into())
                .await?;
        assert_eq!(initial.identity, migrated.identity);
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&migrated.pool)
            .await?;
        assert_eq!(version, 3);
        migrated.create_channel("new", "owner", 1).await?;
        let identities: Vec<String> =
            sqlx::query_scalar("SELECT host_id FROM execution_channels ORDER BY id")
                .fetch_all(&migrated.pool)
                .await?;
        assert_eq!(identities, ["", "node-one"]);
        let status = migrated.inspect_execution("owner", "existing").await?;
        assert_eq!(status.state, "lost");
        assert_eq!(status.reason.as_deref(), Some("service_restarted"));
        Ok(())
    }
}
