mod collect;

use super::{
    Store,
    jobs::insert_job,
    retention::{append_events, prune_acknowledged},
    storage_error,
};
use crate::{Checked, Result};
use remote_codex_protocol::{CommandApproval, Fault, SessionPermissions};
use serde_json::{Value, json};
use sqlx::{Sqlite, SqliteConnection, SqliteExecutor, Transaction};
use std::time::Duration;

pub(crate) struct Operation<'a> {
    pub channel: &'a str,
    pub profile: &'a str,
    pub id: &'a str,
    pub digest: &'a str,
    pub message: &'a Value,
    pub replay: bool,
    pub approval: Option<&'a CommandApproval>,
    pub permissions: Option<&'a SessionPermissions>,
    pub job_kind: Option<&'a str>,
    pub authorization: Result<()>,
}

pub(crate) enum Dispatch {
    Forward(Option<String>),
    Handled,
}

impl Store {
    pub async fn create_channel(&self, id: &str, profile: &str, revision: i64) -> Result<()> {
        self.retire_closed_evidence().await?;
        sqlx::query(
            "INSERT INTO execution_channels(id,profile,revision,state,service_instance,boot_id,host_id) VALUES(?,?,?,'running',?,?,?)",
        )
        .bind(id)
        .bind(profile)
        .bind(revision)
        .bind(&self.instance)
        .bind(&self.boot_id)
        .bind(&self.host_id)
        .execute(&self.pool)
        .await
        .checked("EXECUTION_CONFLICT", "execution channel already exists")?;
        Ok(())
    }
    pub async fn channel_owner(&self, id: &str) -> Result<Option<String>> {
        sqlx::query_scalar("SELECT profile FROM execution_channels WHERE id=?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|error| ledger_error("cannot read execution owner", error))
    }
    pub async fn mark_channel_lost(&self, id: &str) -> Result<()> {
        let mut tx = self
            .begin_ledger_write("cannot begin execution retirement")
            .await?;
        sqlx::query("UPDATE execution_channels SET state='lost',lost_reason=coalesce(lost_reason,'executor_stopped') WHERE id=?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .checked("STORAGE_ERROR", "cannot close execution")?;
        sqlx::query("UPDATE jobs SET state='unknown',updated_at=unixepoch() WHERE channel=? AND state IN ('starting','running')")
            .bind(id)
            .execute(&mut *tx)
            .await
            .checked("STORAGE_ERROR", "cannot reconcile execution")?;
        tx.commit()
            .await
            .checked("STORAGE_ERROR", "cannot commit execution retirement")
    }
    pub async fn append_event(&self, channel: &str, value: &Value) -> Result<i64> {
        let mut tx = self
            .begin_ledger_write("cannot append execution event")
            .await?;
        let cursor = append_events(&mut tx, channel, std::slice::from_ref(value)).await?;
        tx.commit()
            .await
            .checked("STORAGE_ERROR", "cannot commit execution event")?;
        Ok(cursor)
    }

    pub async fn execution_events(&self, channel: &str, after: i64) -> Result<Vec<(i64, Value)>> {
        let floor: i64 =
            sqlx::query_scalar("SELECT replay_floor FROM execution_channels WHERE id=?")
                .bind(channel)
                .fetch_one(&self.pool)
                .await
                .map_err(|error| ledger_error("cannot inspect replay floor", error))?;
        if after < floor {
            return Err(Fault {
                code: "EXECUTION_REPLAY_EXPIRED".into(),
                message: "execution replay buffer expired; inspect retained jobs".into(),
                outcome_unknown: true,
            });
        }
        let rows:Vec<(i64,String)>=sqlx::query_as("SELECT cursor,record FROM exec_events WHERE channel=? AND cursor>? ORDER BY cursor LIMIT 64")
            .bind(channel).bind(after).fetch_all(&self.pool).await
            .map_err(|error| ledger_error("cannot read execution responses", error))?;
        rows.into_iter()
            .map(|(cursor, record)| {
                Ok((
                    cursor,
                    serde_json::from_str(&record)
                        .checked("STORAGE_ERROR", "invalid execution response")?,
                ))
            })
            .collect()
    }

    pub async fn operation_state(&self, id: &str, digest: &str) -> Result<Option<Option<Value>>> {
        operation_state(&self.pool, id, digest).await
    }

    pub async fn link_operation(&self, id: &str, cursor: i64) -> Result<()> {
        sqlx::query("UPDATE operations SET event_cursor=? WHERE id=?")
            .bind(cursor)
            .bind(id)
            .execute(&self.pool)
            .await
            .checked("STORAGE_ERROR", "cannot link execution result")?;
        Ok(())
    }

    pub(crate) async fn dispatch_operation(&self, operation: Operation<'_>) -> Result<Dispatch> {
        let Operation {
            channel,
            profile,
            id,
            digest,
            message,
            replay,
            approval,
            permissions,
            job_kind,
            authorization,
        } = operation;
        let key = format!("{channel}/{id}");
        let receipt = json!({"method":"remoteCodex/operationAccepted","params":{"operation":id}});
        let mut tx = self
            .begin_ledger_write("cannot record execution dispatch")
            .await?;
        let (response, disposition) = if let Some(response) =
            operation_state(&mut *tx, &key, digest).await?
        {
            // A reconnect reads the original reply from the event stream. Only
            // an explicit repeat needs the cached reply appended again.
            (
                response.filter(|value| !replay && !value.is_null()),
                Dispatch::Handled,
            )
        } else {
            insert_operation(&mut tx, &key, digest).await?;
            let authorization = match (authorization, approval, permissions) {
                (Ok(()), Some(grant), _) if !record_approval(&mut tx, grant).await? => {
                    Err(Fault::new(
                        "APPROVAL_REUSED",
                        "approval has already authorized another operation",
                    ))
                }
                (Ok(()), _, Some(grant)) if !record_permissions(&mut tx, grant).await? => {
                    Err(Fault::new(
                        "APPROVAL_MISMATCH",
                        "session permission identity reused in another context",
                    ))
                }
                (decision, _, _) => decision,
            };
            match authorization {
                Ok(()) => {
                    let job = match job_kind {
                        Some(kind) => Some(
                            insert_job(&mut *tx, profile, channel, &message["params"], kind)
                                .await?,
                        ),
                        None => None,
                    };
                    if message.get("id").is_none() || message.get("method").is_none() {
                        write_operation_result(&mut *tx, &key, &Value::Null, None).await?;
                    }
                    (None, Dispatch::Forward(job))
                }
                Err(error) => {
                    let response = json!({"id":message["id"],"error":{"code":-32000,"message":error.to_string()}});
                    write_operation_result(&mut *tx, &key, &response, None).await?;
                    (Some(response), Dispatch::Handled)
                }
            }
        };
        if let Some(response) = response {
            append_events(&mut tx, channel, &[response, receipt]).await?;
        } else {
            append_events(&mut tx, channel, &[receipt]).await?;
        }
        tx.commit()
            .await
            .checked("STORAGE_ERROR", "cannot commit execution dispatch")?;
        Ok(disposition)
    }

    pub async fn acknowledge_events(&self, channel: &str, cursor: i64) -> Result<()> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|error| ledger_error("cannot retire acknowledged execution results", error))?;
        prune_acknowledged(&mut tx, channel, cursor).await?;
        sqlx::query("UPDATE operations SET result='null' WHERE event_cursor<=? AND substr(id,1,instr(id,'/')-1)=? AND result<>'null'")
            .bind(cursor).bind(channel).execute(&mut *tx).await
            .map_err(|error| ledger_error("cannot compact acknowledged execution results", error))?;
        tx.commit()
            .await
            .map_err(|error| ledger_error("cannot commit replay cleanup", error))
    }

    pub(super) async fn begin_ledger_write(
        &self,
        message: &str,
    ) -> Result<Transaction<'static, Sqlite>> {
        // No transaction, event or dispatch intent exists after a failed BEGIN.
        // The caller retains the same pending item and can cancel the wait.
        loop {
            match self.pool.begin_with("BEGIN IMMEDIATE").await {
                Ok(transaction) => return Ok(transaction),
                Err(error) if ledger_busy(&error) => {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                Err(_) => return Err(Fault::new("STORAGE_ERROR", message)),
            }
        }
    }
}

pub(super) fn ledger_error(message: &str, error: sqlx::Error) -> Fault {
    let code = if ledger_busy(&error) {
        "EXECUTION_LEDGER_BUSY"
    } else {
        "STORAGE_ERROR"
    };
    Fault::new(code, message)
}

fn ledger_busy(error: &sqlx::Error) -> bool {
    const SQLITE_BUSY: i32 = 5;
    const SQLITE_LOCKED: i32 = 6;
    error
        .as_database_error()
        .and_then(|error| error.code()?.parse::<i32>().ok())
        .is_some_and(|code| matches!(code & 0xff, SQLITE_BUSY | SQLITE_LOCKED))
}

async fn operation_state<'e>(
    db: impl SqliteExecutor<'e>,
    id: &str,
    digest: &str,
) -> Result<Option<Option<Value>>> {
    match read_operation(db, id).await? {
        None => Ok(None),
        Some((old, _)) if old != digest => Err(Fault::new(
            "REQUEST_CONFLICT",
            "request identity reused with different arguments",
        )),
        Some((_, result)) => Ok(Some(
            result
                .map(|value| {
                    serde_json::from_str(&value)
                        .checked("STORAGE_ERROR", "invalid execution result")
                })
                .transpose()?,
        )),
    }
}

pub(super) async fn read_operation<'e>(
    db: impl SqliteExecutor<'e>,
    id: &str,
) -> Result<Option<(String, Option<String>)>> {
    sqlx::query_as("SELECT digest,result FROM operations WHERE id=?")
        .bind(id)
        .fetch_optional(db)
        .await
        .map_err(|error| storage_error("cannot inspect operation", error))
}

pub(super) async fn insert_operation(
    db: &mut SqliteConnection,
    id: &str,
    digest: &str,
) -> Result<()> {
    sqlx::query("INSERT INTO operations(id,digest) VALUES(?,?)")
        .bind(id)
        .bind(digest)
        .execute(db)
        .await
        .map_err(|error| storage_error("cannot persist operation intent", error))?;
    Ok(())
}

pub(super) async fn write_operation_result<'e>(
    db: impl SqliteExecutor<'e>,
    id: &str,
    result: &Value,
    cursor: Option<i64>,
) -> Result<()> {
    sqlx::query("UPDATE operations SET result=?,event_cursor=coalesce(?,event_cursor) WHERE id=?")
        .bind(result.to_string())
        .bind(cursor)
        .bind(id)
        .execute(db)
        .await
        .checked("STORAGE_ERROR", "cannot persist operation result")?;
    Ok(())
}

async fn record_permissions(db: &mut SqliteConnection, grant: &SessionPermissions) -> Result<bool> {
    let written = sqlx::query("INSERT INTO session_permissions(id,channel,thread) VALUES(?,?,?) ON CONFLICT(id) DO UPDATE SET id=id WHERE channel=excluded.channel AND thread=excluded.thread")
        .bind(&grant.id).bind(&grant.channel).bind(&grant.thread).execute(db).await
        .checked("STORAGE_ERROR", "cannot record session permissions")?;
    Ok(written.rows_affected() == 1)
}

async fn record_approval(db: &mut SqliteConnection, grant: &CommandApproval) -> Result<bool> {
    let written = sqlx::query("INSERT INTO execution_approvals(id,channel,thread,turn,item,argv,cwd) VALUES(?,?,?,?,?,?,?) ON CONFLICT(id) DO NOTHING")
        .bind(&grant.id).bind(&grant.channel).bind(&grant.thread).bind(&grant.turn).bind(&grant.item)
        .bind(json!(grant.argv).to_string()).bind(&grant.cwd).execute(db).await
        .checked("STORAGE_ERROR", "cannot record approval")?;
    Ok(written.rows_affected() == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::sqlite_options_for_fs;
    use sqlx::{Connection, sqlite::SqliteLockingMode};

    fn required_fault<T>(result: Result<T>, operation: &str) -> std::result::Result<Fault, String> {
        result
            .err()
            .ok_or_else(|| format!("{operation} unexpectedly succeeded"))
    }

    #[tokio::test]
    async fn held_ledger_lock_is_retryable_without_acknowledging_results()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path().join("state");
        crate::paths::private(&root)?;
        let database = root.join("execution.sqlite3");
        let options = sqlite_options_for_fs(true).busy_timeout(Duration::from_millis(40));
        let store = Store::open_with_options(
            &root,
            options.clone(),
            true,
            "fixture-boot".into(),
            "fixture-host".into(),
        )
        .await?;
        let channel = "fixture-channel";
        let owner = "fixture-profile";
        let operation = "fixture-channel/fixture-operation";
        store.create_channel(channel, owner, 1).await?;
        let result = json!({"fixture":true});
        let cursor = store.append_event(channel, &result).await?;
        let mut holder = SqliteConnection::connect_with(
            &options
                .filename(&database)
                .locking_mode(SqliteLockingMode::Normal),
        )
        .await?;
        insert_operation(&mut holder, operation, "fixture-digest").await?;
        write_operation_result(&mut holder, operation, &result, Some(cursor)).await?;
        let mut lock = holder.begin_with("BEGIN IMMEDIATE").await?;
        for error in [
            required_fault(store.execution_events(channel, 0).await, "read held events")?,
            required_fault(store.channel_owner(channel).await, "read held owner")?,
            required_fault(
                store.inspect_execution(owner, channel).await,
                "inspect held execution",
            )?,
            required_fault(
                store.acknowledge_events(channel, cursor).await,
                "acknowledge held events",
            )?,
        ] {
            assert_eq!(error.code, "EXECUTION_LEDGER_BUSY");
            assert!(!error.outcome_unknown);
        }
        let (_, stored) = read_operation(&mut *lock, operation)
            .await?
            .ok_or("missing operation")?;
        assert_eq!(stored, Some(result.to_string()));
        lock.rollback().await?;

        assert_eq!(
            store.execution_events(channel, 0).await?,
            vec![(cursor, result)]
        );
        for _ in 0..2 {
            store.acknowledge_events(channel, cursor).await?;
            let (_, stored) = read_operation(&mut holder, operation)
                .await?
                .ok_or("missing operation")?;
            assert_eq!(stored.as_deref(), Some("null"));
        }
        assert_eq!(
            required_fault(
                store.execution_events("missing", 0).await,
                "read missing channel"
            )?
            .code,
            "STORAGE_ERROR"
        );
        assert_eq!(
            required_fault(
                store.inspect_execution("other", channel).await,
                "inspect another profile's execution",
            )?
            .code,
            "EXECUTION_NOT_FOUND"
        );
        Ok(())
    }

    #[tokio::test]
    async fn pending_ledger_write_can_be_cancelled_or_committed_once_after_release()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path().join("state");
        crate::paths::private(&root)?;
        let options = sqlite_options_for_fs(true).busy_timeout(Duration::from_millis(40));
        let store = Store::open_with_options(
            &root,
            options.clone(),
            true,
            "fixture-boot".into(),
            "fixture-host".into(),
        )
        .await?;
        let channel = "fixture-channel";
        store.create_channel(channel, "fixture-profile", 1).await?;
        let mut holder = SqliteConnection::connect_with(
            &options
                .filename(root.join("execution.sqlite3"))
                .locking_mode(SqliteLockingMode::Normal),
        )
        .await?;
        let lock = holder.begin_with("BEGIN IMMEDIATE").await?;
        let delay = Duration::from_millis(150);
        let cancelled = json!({"fixture":"cancelled"});
        let mut write = Box::pin(store.append_event(channel, &cancelled));
        assert!(tokio::time::timeout(delay, &mut write).await.is_err());
        drop(write);
        lock.rollback().await?;
        assert!(store.execution_events(channel, 0).await?.is_empty());

        let lock = holder.begin_with("BEGIN IMMEDIATE").await?;
        let retained = json!({"fixture":"retained"});
        let mut write = Box::pin(store.append_event(channel, &retained));
        assert!(tokio::time::timeout(delay, &mut write).await.is_err());
        lock.rollback().await?;
        let cursor = tokio::time::timeout(Duration::from_secs(3), write).await??;
        assert_eq!(
            store.execution_events(channel, 0).await?,
            vec![(cursor, retained)]
        );
        Ok(())
    }
}
