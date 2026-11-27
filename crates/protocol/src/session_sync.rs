use serde::{Deserialize, Serialize};

pub const SESSION_SYNC_CAPABILITY: &str = "session-sync-v1";
pub const SYNC_CHUNK: usize = 256 * 1024;
pub const MAX_SYNC_ROLLOUT: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedSessionManifest {
    pub session_id: String,
    pub title: String,
    pub cwd: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub archived: bool,
    pub execution_mode: String,
    pub codex_version: String,
    pub revision: u64,
    pub rollout_sha256: String,
    pub rollout_bytes: u64,
    pub source_installation: String,
    pub synced_at: i64,
}

#[derive(Serialize, Deserialize)]
pub struct SyncChunk {
    pub manifest: SyncedSessionManifest,
    pub bytes: Vec<u8>,
}

pub fn valid_sync_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
