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
use sqlx::{SqliteConnection, SqliteExecutor};

pub(crate) struct Operation<'a> {
    pub channel: &'a str,
    pub profile: &'a str,
    pub id: &'a str,
    pub digest: &'a str,
    pub message: &'a Value,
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
            .checked("STORAGE_ERROR", "cannot read execution owner")
    }
    pub async fn mark_channel_lost(&self, id: &str) -> Result<()> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .checked("STORAGE_ERROR", "cannot begin execution retirement")?;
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
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .checked("STORAGE_ERROR", "cannot append execution event")?;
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
                .checked("STORAGE_ERROR", "cannot inspect replay floor")?;
        if after < floor {
            return Err(Fault {
                code: "EXECUTION_REPLAY_EXPIRED".into(),
                message: "execution replay buffer expired; inspect retained jobs".into(),
                outcome_unknown: true,
            });
        }
        let rows:Vec<(i64,String)>=sqlx::query_as("SELECT cursor,record FROM exec_events WHERE channel=? AND cursor>? ORDER BY cursor LIMIT 64")
            .bind(channel).bind(after).fetch_all(&self.pool).await.checked("STORAGE_ERROR","cannot read execution responses")?;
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
            approval,
            permissions,
            job_kind,
            authorization,
        } = operation;
        let key = format!("{channel}/{id}");
        let receipt = json!({"method":"remoteCodex/operationAccepted","params":{"operation":id}});
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .checked("STORAGE_ERROR", "cannot record execution dispatch")?;
        let (response, disposition) = if let Some(response) =
            operation_state(&mut *tx, &key, digest).await?
        {
            (response.filter(|value| !value.is_null()), Dispatch::Handled)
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
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.checked(
            "STORAGE_ERROR",
            "cannot retire acknowledged execution results",
        )?;
        prune_acknowledged(&mut tx, channel, cursor).await?;
        sqlx::query("UPDATE operations SET result='null' WHERE event_cursor<=? AND substr(id,1,instr(id,'/')-1)=? AND result<>'null'")
            .bind(cursor).bind(channel).execute(&mut *tx).await
            .checked("STORAGE_ERROR", "cannot compact acknowledged execution results")?;
        tx.commit()
            .await
            .checked("STORAGE_ERROR", "cannot commit replay cleanup")
    }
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
