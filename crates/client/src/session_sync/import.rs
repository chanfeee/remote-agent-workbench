use super::{receipt, rollout};
use crate::{
    Result,
    local::{environment_id, execution_mode},
    store::{ConfigSnapshot, LocalStore},
};
use remote_codex_core::session::{Session, SessionBinding};
use remote_codex_protocol::SyncedSessionManifest;
use std::path::{Path, PathBuf};

pub(super) async fn install(
    store: &LocalStore,
    home: PathBuf,
    binding: SessionBinding,
    manifest: SyncedSessionManifest,
    bytes: Vec<u8>,
    receipt_path: &Path,
) -> Result<Session> {
    let metadata = manifest.clone();
    tokio::task::spawn_blocking(move || rollout::import(&home, &metadata, &bytes))
        .await
        .map_err(std::io::Error::other)??;
    store.save_session(&binding).await?;
    store
        .remember_workspace(&binding.server_id, &binding.session.cwd)
        .await?;
    receipt::save(receipt_path, &manifest)?;
    Ok(binding.session)
}

pub(super) fn binding(
    home: &Path,
    server: &str,
    identity: &str,
    config: &ConfigSnapshot,
    manifest: &SyncedSessionManifest,
) -> Result<SessionBinding> {
    Ok(SessionBinding {
        server_id: server.into(),
        remote_identity: identity.into(),
        environment_id: environment_id(server),
        codex_home: home.to_string_lossy().into_owned(),
        codex_version: manifest.codex_version.clone(),
        execution_mode: execution_mode(&config.effective)?.into(),
        revision: config.revision.saved,
        session: Session {
            id: manifest.session_id.clone(),
            title: manifest.title.clone(),
            cwd: manifest.cwd.clone(),
            created_at: manifest.created_at,
            updated_at: manifest.updated_at,
            archived: manifest.archived,
            state: "idle".into(),
        },
    })
}
