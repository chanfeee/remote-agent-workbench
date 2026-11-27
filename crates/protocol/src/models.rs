use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Environment values can be secret; never derive Debug for this type.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteConfig {
    pub values: BTreeMap<String, String>,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum ExecutionRuntime {
    Managed {
        version: String,
        platform: String,
        archive_sha256: String,
    },
    Installed {
        path: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub identity: String,
    pub home: String,
    pub user: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    pub version: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub build_id: String,
    #[serde(default)]
    pub service_instance: String,
    #[serde(default)]
    pub boot_id: String,
}

#[cfg(test)]
mod tests {
    use super::Hello;
    use serde_json::{from_value, json, to_value};

    #[test]
    fn hostname_is_optional_on_version_four() -> serde_json::Result<()> {
        let mut hello: Hello = from_value(json!({
            "protocol": 4,
            "identity": "server",
            "home": "/home/user",
            "user": "user",
            "version": "fixture"
        }))?;
        assert_eq!(hello.protocol, crate::VERSION);
        assert_eq!(hello.hostname, None);
        assert!(to_value(&hello)?.get("hostname").is_none());

        hello.hostname = Some("lxplus929".into());
        let connected: Hello = from_value(to_value(&hello)?)?;
        assert_eq!(connected.hostname.as_deref(), Some("lxplus929"));
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub process_id: String,
    pub kind: String,
    pub channel: String,
    pub thread: Option<String>,
    pub cwd: String,
    pub state: String,
    pub exit_code: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    pub output_truncated: bool,
}

impl Job {
    pub fn is_running(&self) -> bool {
        matches!(self.state.as_str(), "starting" | "running")
    }

    pub fn page_cursor(&self) -> String {
        format!("{}:{}", self.created_at, self.id)
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct JobsPage {
    pub jobs: Vec<Job>,
    pub next_cursor: Option<String>,
}

impl JobsPage {
    pub fn limit(limit: Option<u32>) -> usize {
        limit.unwrap_or(50).clamp(1, 200) as usize
    }

    pub fn decode_cursor(cursor: &str) -> Result<(i64, &str), crate::Fault> {
        cursor
            .split_once(':')
            .filter(|(_, id)| !id.is_empty())
            .and_then(|(time, id)| time.parse().ok().map(|time| (time, id)))
            .ok_or_else(|| crate::Fault::new("INVALID_CURSOR", "invalid jobs page cursor"))
    }

    pub fn validate_state(state: Option<&str>) -> Result<(), crate::Fault> {
        match state {
            None | Some("running" | "completed" | "failed" | "cancelled" | "unknown") => Ok(()),
            Some(_) => Err(crate::Fault::new(
                "INVALID_JOB_STATE",
                "invalid jobs state filter",
            )),
        }
    }

    /// Build a page from ordered results that include at most one lookahead row.
    pub fn from_rows(mut jobs: Vec<Job>, limit: usize) -> Self {
        let has_more = jobs.len() > limit;
        jobs.truncate(limit);
        let next_cursor = jobs.last().filter(|_| has_more).map(Job::page_cursor);
        Self { jobs, next_cursor }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct JobOutputChunk {
    pub stream: String,
    pub text: String,
}

/// A native process/output notification's persisted params. `chunk` is base64.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobOutputRecord {
    pub process_id: String,
    pub seq: i64,
    pub stream: String,
    pub chunk: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct JobOutputPage {
    pub job: Job,
    pub chunks: Vec<JobOutputRecord>,
    pub next_cursor: i64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    pub executable: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionCommand {
    pub argv: Vec<String>,
    pub cwd: String,
}

pub const EXECUTION_RECOVERY_CAPABILITY: &str = "execution-recovery-v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExecutionStatus {
    pub channel: String,
    pub service_instance: String,
    pub boot_id: String,
    pub state: String,
    pub reason: Option<String>,
    pub replay_floor: i64,
    pub unknown_operations: i64,
    #[serde(default)]
    pub evidence_available: bool,
}
