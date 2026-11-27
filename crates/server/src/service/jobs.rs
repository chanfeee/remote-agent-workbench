use super::Service;
use crate::{
    Result,
    execution::{Input, job_not_running, job_unavailable},
};
use serde_json::{Value, json};
use tokio::sync::oneshot;

impl Service {
    pub(super) async fn cancel_job(&self, profile: &str, id: &str) -> Result<Value> {
        let job = self.store.job(profile, id).await?;
        if !job.is_running() {
            return Err(job_not_running());
        }
        let execution = self
            .executions
            .lock()
            .await
            .get(&job.channel)
            .cloned()
            .ok_or_else(job_unavailable)?;
        let (reply, result) = oneshot::channel();
        execution
            .send(Input::TerminateProcess {
                process_id: job.process_id.clone(),
                job_id: job.id.clone(),
                reply,
            })
            .map_err(|error| {
                if error.outcome_unknown {
                    job_unavailable()
                } else {
                    error
                }
            })?;
        result.await.map_err(|_| job_unavailable())??;
        Ok(json!({"cancelled": true, "job": job}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use remote_codex_protocol::{Call, Request, VERSION};

    #[tokio::test]
    async fn cancellation_requires_an_owned_active_job_and_live_executor()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let service = Service::open(&root.path().join("state")).await?;
        let id = service
            .store
            .record_job(
                "owner",
                "channel",
                &json!({"processId":"process"}),
                "command",
            )
            .await?;
        let request = |profile: &str| Call {
            protocol: VERSION,
            id: "cancel".into(),
            profile: profile.into(),
            expected_identity: Some(service.store.identity.clone()),
            request: Request::CancelJob { id: id.clone() },
        };
        let other = service.dispatch(&request("other")).await;
        assert!(
            matches!(&other, Err(fault) if fault.code == "JOB_NOT_FOUND"),
            "{other:?}"
        );
        let unavailable = service.dispatch(&request("owner")).await;
        assert!(
            matches!(&unavailable, Err(fault) if fault.code == "JOB_UNAVAILABLE"),
            "{unavailable:?}"
        );
        service
            .store
            .set_job_state(&id, "completed", Some(0))
            .await?;
        let finished = service.dispatch(&request("owner")).await;
        assert!(
            matches!(&finished, Err(fault) if fault.code == "JOB_NOT_RUNNING"),
            "{finished:?}"
        );
        Ok(())
    }
}
