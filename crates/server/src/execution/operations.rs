use super::policy;
use crate::{
    Result,
    config::Runtime,
    storage::{Dispatch, Operation, Store},
};
use remote_codex_adapter::executor::Executor;
use remote_codex_protocol::{CommandApproval, Fault, SessionPermissions};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct Operations {
    pending: HashMap<String, Pending>,
    jobs: HashMap<String, String>,
    writable_handles: HashSet<String>,
}

struct Pending {
    original: Value,
    job: Option<(String, String)>,
    handle: HandleAction,
}

enum HandleAction {
    None,
    Open { writable: bool },
    Close(String),
}

impl Operations {
    pub(super) fn idle(&self) -> bool {
        self.pending.is_empty()
    }

    pub(super) fn has_process(&self, process: &str, job: &str) -> bool {
        self.jobs.get(process).is_some_and(|id| id == job)
    }

    pub(super) async fn dispatch(
        &mut self,
        identity: (&str, &str),
        runtime: &Runtime,
        store: &Store,
        backend: &mut Executor,
        authorized: (&str, Option<&CommandApproval>, Option<&SessionPermissions>),
        mut message: Value,
    ) -> Result<()> {
        let (channel, profile) = identity;
        let (operation, approval, permissions) = authorized;
        let method = message["method"].as_str();
        let original = message.get("id").cloned();
        let digest = format!(
            "{:x}",
            Sha256::digest(
                json!({"message":message,"approval":approval,"permissions":permissions})
                    .to_string()
            )
        );
        let handle = message.pointer("/params/handleId").and_then(Value::as_str);
        let authorization = match (approval, permissions) {
            _ if self.pending.len() >= 64 && original.is_some() && method.is_some() => Err(
                Fault::new("EXECUTION_BUSY", "too many pending execution requests"),
            ),
            (Some(_), Some(_)) => Err(Fault::new(
                "APPROVAL_MISMATCH",
                "multiple execution authorization scopes",
            )),
            (_, Some(grant)) if !policy::matches_permissions(grant, channel, &message) => {
                Err(Fault::new(
                    "APPROVAL_MISMATCH",
                    "session permissions do not authorize this operation",
                ))
            }
            (Some(grant), _) if !grant.valid_for(channel, operation, &message) => Err(Fault::new(
                "APPROVAL_MISMATCH",
                "approval does not authorize this operation",
            )),
            _ => policy::validate(
                runtime,
                &message,
                approval.is_some(),
                permissions.is_some(),
                handle.is_some_and(|id| self.writable_handles.contains(id)),
            ),
        };
        let job_kind = (method == Some("process/start")).then(|| {
            if policy::authorized_mcp(runtime, &message["params"]) {
                "mcp"
            } else {
                "command"
            }
        });
        // Commit the intent before forwarding so reconnects cannot dispatch it twice.
        let Dispatch::Forward(job) = store
            .dispatch_operation(Operation {
                channel,
                profile,
                id: operation,
                digest: &digest,
                message: &message,
                approval,
                permissions,
                job_kind,
                authorization,
            })
            .await?
        else {
            return Ok(());
        };
        let job = job
            .zip(message.pointer("/params/processId").and_then(Value::as_str))
            .map(|(id, process)| {
                self.jobs
                    .entry(process.into())
                    .or_insert_with(|| id.clone());
                (process.to_owned(), id)
            });
        let handle = match (method, handle) {
            (Some("fs/open"), _) => HandleAction::Open {
                writable: policy::writable_open(&message["params"]),
            },
            (Some("fs/close"), Some(id)) => {
                self.writable_handles.remove(id);
                HandleAction::Close(id.into())
            }
            _ => HandleAction::None,
        };
        if let Some(original) = original
            && method.is_some()
        {
            message["id"] = Value::String(operation.into());
            self.pending.insert(
                operation.into(),
                Pending {
                    original,
                    job,
                    handle,
                },
            );
        }
        backend.send(&message).await
    }

    pub(super) async fn collect(
        &mut self,
        channel: &str,
        store: &Store,
        mut value: Value,
    ) -> Result<()> {
        match value["method"].as_str() {
            None if value.get("method").is_none() => {
                let Some(operation) = value["id"].as_str().map(str::to_owned) else {
                    return Ok(());
                };
                let Some(request) = self.pending.remove(&operation) else {
                    return Ok(());
                };
                value["id"] = request.original;
                let changed = store
                    .collect_response(
                        channel,
                        &operation,
                        request.job.as_ref().map(|(_, id)| id.as_str()),
                        &value,
                    )
                    .await?;
                if value.get("error").is_none() {
                    match request.handle {
                        HandleAction::Open { writable } => {
                            if let Some(id) =
                                value.pointer("/result/handleId").and_then(Value::as_str)
                            {
                                if writable {
                                    self.writable_handles.insert(id.into());
                                } else {
                                    self.writable_handles.remove(id);
                                }
                            }
                        }
                        HandleAction::Close(id) => {
                            self.writable_handles.remove(&id);
                        }
                        HandleAction::None => {}
                    }
                }
                if let Some((process, id)) = request.job {
                    if value.get("error").is_some() {
                        if self.jobs.get(&process) == Some(&id) {
                            self.jobs.remove(&process);
                        }
                    } else if changed {
                        self.jobs.insert(process, id);
                    }
                }
            }
            Some("process/exited") => {
                let job = value
                    .pointer("/params/processId")
                    .and_then(Value::as_str)
                    .and_then(|process| self.jobs.remove(process));
                store.collect_exit(channel, job.as_deref(), &value).await?;
            }
            _ => {
                store.append_event(channel, &value).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn collect_output(
        &self,
        channel: &str,
        store: &Store,
        values: &[Value],
    ) -> Result<()> {
        store.collect_output(channel, values, &self.jobs).await
    }
}
