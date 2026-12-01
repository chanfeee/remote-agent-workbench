use super::{Store, append_events, write_operation_result};
use crate::{
    Checked, Result,
    storage::jobs::{append_output, find_job, update_job},
};
use serde_json::Value;
use std::collections::HashMap;

impl Store {
    pub(crate) async fn collect_response(
        &self,
        channel: &str,
        operation: &str,
        job: Option<&str>,
        response: &Value,
    ) -> Result<bool> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .checked("STORAGE_ERROR", "cannot collect execution response")?;
        let mut changed = false;
        if let Some(job) = job {
            let state = if response.get("error").is_some() {
                "failed"
            } else {
                "running"
            };
            changed = update_job(&mut *tx, job, state, None).await?;
        }
        let cursor = append_events(&mut tx, channel, std::slice::from_ref(response)).await?;
        write_operation_result(
            &mut *tx,
            &format!("{channel}/{operation}"),
            response,
            Some(cursor),
        )
        .await?;
        tx.commit()
            .await
            .checked("STORAGE_ERROR", "cannot commit execution response")?;
        Ok(changed)
    }

    pub(crate) async fn collect_exit(
        &self,
        channel: &str,
        known: Option<&str>,
        value: &Value,
        changes: Option<Value>,
    ) -> Result<()> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .checked("STORAGE_ERROR", "cannot collect process exit")?;
        if let Some(process) = value.pointer("/params/processId").and_then(Value::as_str) {
            let found;
            let job = match known {
                Some(id) => Some(id),
                None => {
                    found = find_job(&mut *tx, channel, process).await?;
                    found.as_deref()
                }
            };
            if let Some(job) = job {
                let code = value.pointer("/params/exitCode").and_then(Value::as_i64);
                let state = if code == Some(0) {
                    "completed"
                } else {
                    "failed"
                };
                update_job(&mut *tx, job, state, code).await?;
            }
        }
        if let Some(changes) = changes {
            append_events(&mut tx, channel, &[changes, value.clone()]).await?;
        } else {
            append_events(&mut tx, channel, std::slice::from_ref(value)).await?;
        }
        tx.commit()
            .await
            .checked("STORAGE_ERROR", "cannot commit process exit")
    }

    pub(crate) async fn collect_output(
        &self,
        channel: &str,
        values: &[Value],
        jobs: &HashMap<String, String>,
    ) -> Result<()> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .checked("STORAGE_ERROR", "cannot collect process output")?;
        for value in values {
            let params = &value["params"];
            if let Some(process) = params["processId"].as_str() {
                let found;
                let job = match jobs.get(process) {
                    Some(id) => Some(id.as_str()),
                    None => {
                        found = find_job(&mut *tx, channel, process).await?;
                        found.as_deref()
                    }
                };
                if let Some(job) = job {
                    append_output(&mut tx, job, params).await?;
                }
            }
        }
        append_events(&mut tx, channel, values).await?;
        tx.commit()
            .await
            .checked("STORAGE_ERROR", "cannot commit process output")
    }
}
