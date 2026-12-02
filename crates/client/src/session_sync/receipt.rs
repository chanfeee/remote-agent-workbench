use crate::{ClientError, Result, store::private_directory};
use remote_codex_core::session::Session;
use remote_codex_protocol::SyncedSessionManifest;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Deserialize, Serialize)]
pub(super) struct Receipt {
    revision: u64,
    sha256: String,
    #[serde(default)]
    metadata: Option<SyncedMetadata>,
}

#[derive(Deserialize, Serialize)]
struct SyncedMetadata {
    title: String,
    archived: bool,
    cwd: String,
}

impl Receipt {
    pub(super) fn matches(&self, manifest: &SyncedSessionManifest) -> bool {
        self.revision == manifest.revision && self.sha256 == manifest.rollout_sha256
    }

    pub(super) fn matches_local(
        &self,
        session: Option<&Session>,
        sha256: &str,
        remote: &SyncedSessionManifest,
    ) -> bool {
        self.sha256 == sha256
            && match &self.metadata {
                Some(metadata) => session.is_some_and(|session| {
                    metadata.title == session.title
                        && metadata.archived == session.archived
                        && metadata.cwd == session.cwd
                }),
                // Without a metadata baseline, protect editable fields and allow new remote turns.
                None => session.is_none_or(|session| {
                    session.title == remote.title
                        && session.cwd == remote.cwd
                        && session.archived == remote.archived
                }),
            }
    }
}

pub(super) fn path(root: &Path, server: &str, dir: Option<&str>, home: &Path, id: &str) -> PathBuf {
    let key = format!(
        "{server}\0{}\0{}\0{id}",
        dir.unwrap_or_default(),
        home.display()
    );
    root.join("session-sync")
        .join(format!("{:x}.json", Sha256::digest(key.as_bytes())))
}

pub(super) fn load(path: &Path) -> Result<Option<Receipt>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn save(path: &Path, manifest: &SyncedSessionManifest) -> Result<()> {
    let parent = path
        .parent()
        .ok_or(ClientError::Argument("invalid sync receipt destination"))?;
    private_directory(parent)?;
    let file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(
        file.as_file(),
        &Receipt {
            revision: manifest.revision,
            sha256: manifest.rollout_sha256.clone(),
            metadata: Some(SyncedMetadata {
                title: manifest.title.clone(),
                archived: manifest.archived,
                cwd: manifest.cwd.clone(),
            }),
        },
    )?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}
