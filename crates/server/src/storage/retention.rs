use super::{Store, execution::ledger_error};
use crate::{Checked, Result};
use serde_json::Value;
use sqlx::SqliteConnection;

impl Store {
    /// Keep replay/operation evidence for the most recent closed channels.
    /// Job history has separate age, count and output limits.
    pub(super) async fn retire_closed_evidence(&self) -> Result<()> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .checked("STORAGE_ERROR", "cannot retire recovery evidence")?;
        let channels: Vec<String> = sqlx::query_scalar("SELECT id FROM execution_channels WHERE state='lost' AND coalesce(lost_reason,'')<>'evidence_expired' ORDER BY created_at DESC,rowid DESC LIMIT -1 OFFSET 32")
            .fetch_all(&mut *tx).await.checked("STORAGE_ERROR", "cannot inspect closed executions")?;
        for channel in channels {
            sqlx::query("DELETE FROM operations WHERE substr(id,1,instr(id,'/')-1)=?")
                .bind(&channel)
                .execute(&mut *tx)
                .await
                .checked("STORAGE_ERROR", "cannot retire closed operation evidence")?;
            for statement in [
                "DELETE FROM exec_events WHERE channel=?",
                "DELETE FROM execution_approvals WHERE channel=?",
                "DELETE FROM session_permissions WHERE channel=?",
            ] {
                sqlx::query(statement)
                    .bind(&channel)
                    .execute(&mut *tx)
                    .await
                    .checked("STORAGE_ERROR", "cannot retire closed execution evidence")?;
            }
            sqlx::query("UPDATE execution_channels SET lost_reason='evidence_expired',replay_bytes=0 WHERE id=?").bind(channel).execute(&mut *tx).await.checked("STORAGE_ERROR", "cannot record expired recovery evidence")?;
        }
        retire_old_jobs(&mut tx).await?;
        tx.commit()
            .await
            .checked("STORAGE_ERROR", "cannot commit recovery retention")
    }
}

pub(super) async fn retire_old_jobs(db: &mut SqliteConnection) -> Result<()> {
    // Every limit trims an oldest suffix of the same terminal-job ordering.
    let cutoff: Option<(i64, i64, i64)> = sqlx::query_as(
        "SELECT updated_at,created_at,job_row FROM (
            SELECT updated_at,created_at,rowid AS job_row,
                row_number() OVER ordering AS position,
                sum(output_bytes) OVER ordering AS bytes
            FROM jobs WHERE state NOT IN ('starting','running')
            WINDOW ordering AS (ORDER BY updated_at DESC,created_at DESC,rowid DESC)
        ) WHERE updated_at<unixepoch()-30*86400 OR position>500 OR bytes>268435456
        ORDER BY position LIMIT 1",
    )
    .fetch_optional(&mut *db)
    .await
    .checked("STORAGE_ERROR", "cannot inspect job retention bounds")?;
    if let Some((updated, created, row)) = cutoff {
        for statement in [
            "DELETE FROM job_output WHERE job IN (
                SELECT id FROM jobs WHERE state NOT IN ('starting','running')
                AND (updated_at,created_at,rowid)<=(?,?,?)
            )",
            "DELETE FROM jobs WHERE state NOT IN ('starting','running')
                AND (updated_at,created_at,rowid)<=(?,?,?)",
        ] {
            sqlx::query(statement)
                .bind(updated)
                .bind(created)
                .bind(row)
                .execute(&mut *db)
                .await
                .checked("STORAGE_ERROR", "cannot retire job history")?;
        }
    }
    Ok(())
}

/// Account for the entire batch before trimming the replay prefix.
pub(super) async fn append_events(
    db: &mut SqliteConnection,
    channel: &str,
    events: &[Value],
) -> Result<i64> {
    let mut added = 0;
    let mut event = 0;
    for value in events {
        let record = serde_json::to_string(value)
            .checked("PROTOCOL_ERROR", "cannot encode executor response")?;
        added += record.len() as i64;
        event = sqlx::query("INSERT INTO exec_events(channel,record) VALUES(?,?)")
            .bind(channel)
            .bind(record)
            .execute(&mut *db)
            .await
            .checked("STORAGE_ERROR", "cannot persist execution response")?
            .last_insert_rowid();
    }
    let mut bytes: i64 =
        sqlx::query_scalar("SELECT replay_bytes+? FROM execution_channels WHERE id=?")
            .bind(added)
            .bind(channel)
            .fetch_one(&mut *db)
            .await
            .checked("STORAGE_ERROR", "cannot account replay storage")?;
    let mut floor = 0;
    // Crossing the replay floor explicitly fails a stale attachment.
    while bytes > 8 * 1024 * 1024 {
        let (cursor, size): (i64,i64) = sqlx::query_as("SELECT cursor,length(CAST(record AS BLOB)) FROM exec_events WHERE channel=? ORDER BY cursor LIMIT 1")
            .bind(channel).fetch_one(&mut *db).await.checked("STORAGE_ERROR","cannot inspect replay buffer")?;
        sqlx::query("DELETE FROM exec_events WHERE cursor=?")
            .bind(cursor)
            .execute(&mut *db)
            .await
            .checked("STORAGE_ERROR", "cannot trim replay buffer")?;
        bytes -= size;
        floor = cursor;
    }
    sqlx::query(
        "UPDATE execution_channels SET replay_bytes=?,replay_floor=max(replay_floor,?) WHERE id=?",
    )
    .bind(bytes)
    .bind(floor)
    .bind(channel)
    .execute(db)
    .await
    .checked("STORAGE_ERROR", "cannot update replay bounds")?;
    Ok(event)
}

pub(super) async fn prune_acknowledged(
    db: &mut SqliteConnection,
    channel: &str,
    ack: i64,
) -> Result<()> {
    let (bytes, floor): (i64,i64) = sqlx::query_as("SELECT coalesce(sum(length(CAST(record AS BLOB))),0),coalesce(max(cursor),0) FROM exec_events WHERE channel=? AND cursor<=? AND cursor NOT IN (SELECT cursor FROM exec_events WHERE channel=? ORDER BY cursor DESC LIMIT 128)")
        .bind(channel).bind(ack).bind(channel).fetch_one(&mut *db).await
        .map_err(|error| ledger_error("cannot inspect acknowledged events", error))?;
    if floor != 0 {
        sqlx::query("DELETE FROM exec_events WHERE channel=? AND cursor<=?")
            .bind(channel)
            .bind(floor)
            .execute(&mut *db)
            .await
            .map_err(|error| ledger_error("cannot retire acknowledged events", error))?;
        sqlx::query("UPDATE execution_channels SET replay_bytes=max(0,replay_bytes-?),replay_floor=max(replay_floor,?) WHERE id=?")
            .bind(bytes).bind(floor).bind(channel).execute(db).await
            .map_err(|error| ledger_error("cannot update replay bounds", error))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn job_retention_trims_age_count_and_bytes_in_terminal_order()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let state = root.path().join("state");
        let store = Store::open(&state).await?;
        // Use synthetic accounted sizes to exercise the byte limit without large files.
        sqlx::raw_sql(
            "WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<503)
            INSERT INTO jobs(id,process_id,kind,profile,channel,cwd,state,updated_at,created_at)
            SELECT 'job-'||n,n,'command','profile','channel','','completed',unixepoch()-n/2,unixepoch()-n FROM seq;
            UPDATE jobs SET updated_at=unixepoch()-31*86400 WHERE id='job-1';
            INSERT INTO jobs(id,process_id,kind,profile,channel,cwd,state,updated_at,output_bytes)
            VALUES ('starting','start','command','profile','channel','','starting',unixepoch()-31*86400,67108864),
                ('running','run','command','profile','channel','','running',unixepoch()-31*86400,67108864);
            INSERT INTO job_output(job,record) SELECT id,'{}' FROM jobs;",
        )
        .execute(&store.pool)
        .await?;
        store.create_channel("new-channel", "profile", 1).await?;
        for retired in ["job-1", "job-502", "job-503"] {
            assert!(
                store
                    .job("profile", retired)
                    .await
                    .is_err_and(|e| e.code == "JOB_NOT_FOUND")
            );
        }
        for retained in ["job-2", "job-501", "starting", "running"] {
            assert_eq!(
                store.job_output("profile", retained, 0).await?["chunks"],
                serde_json::json!([{}])
            );
        }
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM job_output")
            .fetch_one(&store.pool)
            .await?;
        assert_eq!(count, 502);
        sqlx::query("UPDATE jobs SET output_bytes=67108864 WHERE id IN ('job-2','job-3','job-4','job-5','job-6')")
            .execute(&store.pool).await?;
        store.retire_closed_evidence().await?;
        let retained: Vec<String> = sqlx::query_scalar("SELECT job FROM job_output ORDER BY job")
            .fetch_all(&store.pool)
            .await?;
        assert_eq!(
            retained,
            ["job-2", "job-3", "job-4", "job-5", "running", "starting"]
        );
        sqlx::query("UPDATE jobs SET output_bytes=0 WHERE state='completed'")
            .execute(&store.pool)
            .await?;
        store.pool.close().await;

        let reopened = Store::open(&state).await?;
        let jobs: Vec<String> = sqlx::query_scalar("SELECT id FROM jobs ORDER BY id")
            .fetch_all(&reopened.pool)
            .await?;
        let output: Vec<String> = sqlx::query_scalar("SELECT job FROM job_output ORDER BY job")
            .fetch_all(&reopened.pool)
            .await?;
        assert_eq!(jobs, ["job-2", "job-3", "job-4", "job-5"]);
        assert_eq!(output, jobs);
        Ok(())
    }
}
