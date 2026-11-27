use super::ServerService;
use crate::{Result, remote::Remote};
use remote_codex_protocol::{BACKGROUND_JOBS_CAPABILITY, Fault, Hello, Request};
use serde::Deserialize;
use std::sync::Arc;

pub use remote_codex_protocol::{Job, JobOutputChunk, JobOutputPage, JobOutputRecord, JobsPage};

impl ServerService {
    pub async fn jobs(
        &self,
        server: &str,
        thread: Option<&str>,
        state: Option<&str>,
        limit: Option<u32>,
        cursor: Option<&str>,
        cached_only: bool,
    ) -> Result<JobsPage> {
        let (remote, supported) = if cached_only {
            let app = &self.client.0;
            app.ensure_open()?;
            let record = app.store.find_connection(server).await?;
            let Some(remote) = app.connections.cached_healthy(&record.id) else {
                return Ok(JobsPage {
                    jobs: Vec::new(),
                    next_cursor: None,
                });
            };
            let supported = supports_background_jobs(&remote.identity);
            (remote, supported)
        } else {
            self.job_remote(server).await?
        };
        let thread = thread.map(str::to_owned);
        if supported {
            let response = remote
                .call(Request::JobsPage {
                    thread,
                    state: state.map(str::to_owned),
                    limit,
                    cursor: cursor.map(str::to_owned),
                })
                .await?;
            return Ok(serde_json::from_value(response)?);
        }

        JobsPage::validate_state(state)?;
        let boundary = cursor.map(JobsPage::decode_cursor).transpose()?;
        let limit = JobsPage::limit(limit);
        let mut jobs: Vec<Job> =
            serde_json::from_value(remote.call(Request::Jobs { thread }).await?)?;
        jobs.retain(|job| {
            let matches = match state {
                None => true,
                Some("running") => job.is_running(),
                Some(state) => job.state == state,
            };
            matches && boundary.is_none_or(|boundary| (job.created_at, job.id.as_str()) < boundary)
        });
        jobs.sort_unstable_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
        Ok(JobsPage::from_rows(jobs, limit))
    }

    pub async fn job_output(&self, server: &str, id: &str, after: i64) -> Result<JobOutputPage> {
        let (remote, _) = self.job_remote(server).await?;
        let response = remote
            .call(Request::JobOutput {
                id: id.into(),
                after,
            })
            .await?;
        Ok(serde_json::from_value(response)?)
    }

    pub async fn cancel_job(&self, server: &str, id: &str) -> Result<Job> {
        let (remote, supported) = self.job_remote(server).await?;
        if !supported {
            return Err(Fault::new(
                "SERVICE_UPDATE_REQUIRED",
                "Update the remote service to cancel background jobs.",
            )
            .into());
        }
        #[derive(Deserialize)]
        struct Cancellation {
            job: Job,
        }
        let response = remote.call(Request::CancelJob { id: id.into() }).await?;
        Ok(serde_json::from_value::<Cancellation>(response)?.job)
    }

    async fn job_remote(&self, server: &str) -> Result<(Arc<Remote>, bool)> {
        let state = &self.client.0;
        state.ensure_open()?;
        let record = state.store.find_connection(server).await?;
        let (remote, hello) = state.connect_with_hello(record, false).await?;
        Ok((remote, supports_background_jobs(&hello)))
    }
}

fn supports_background_jobs(hello: &Hello) -> bool {
    hello
        .capabilities
        .iter()
        .any(|cap| cap == BACKGROUND_JOBS_CAPABILITY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        application::{Client, ClientOptions},
        connection::SshEndpoint,
    };

    #[tokio::test]
    async fn cached_only_jobs_returns_an_empty_page_without_connecting() -> Result<()> {
        let root = tempfile::tempdir()?;
        let client = Client::open(ClientOptions {
            data_dir: Some(root.path().join("state")),
            interactive: true,
            ..Default::default()
        })
        .await?;
        client
            .0
            .store
            .save_connection(&SshEndpoint::parse("jobs-test.invalid", None)?, Some("dev"))
            .await?;

        let page = client
            .servers()
            .jobs("dev", None, Some("running"), None, None, true)
            .await?;
        assert!(page.jobs.is_empty());
        assert!(page.next_cursor.is_none());
        Ok(())
    }
}
