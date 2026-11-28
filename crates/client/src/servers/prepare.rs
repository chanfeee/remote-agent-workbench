use super::{ServerBundle, deploy, start};
use crate::{
    ClientError, Result,
    progress::{PrepareEvent, PrepareStage},
    remote::Remote,
    runtime,
    ssh::SshTransport,
    store::{ConnectionRecord, LocalStore, ServerAccess},
};
use std::path::Path;

pub(super) enum Environment<'a> {
    Setup {
        directory: &'a Path,
        version: &'a str,
    },
    Connect {
        verify_identity: bool,
    },
}

/// Server setup prepares the selected Codex; ordinary SSH connections only ensure the service.
pub(super) async fn environment(
    store: &LocalStore,
    mut record: ConnectionRecord,
    ssh: SshTransport,
    bundle: ServerBundle<'_>,
    mode: Environment<'_>,
    progress: impl Fn(PrepareEvent),
) -> Result<Remote> {
    if bundle.bytes.is_empty() {
        return Err(ClientError::Argument(
            "service bundle missing; use a packaged remote-codex distribution",
        ));
    }
    let snapshot = store.config_snapshot(&record.id).await?;
    let data_dir = snapshot.effective.service_data_dir();
    let setup = matches!(mode, Environment::Setup { .. });
    if let Environment::Setup { directory, version } = mode {
        if let Some(path) = snapshot.effective.remote_codex_path() {
            runtime::verify_installed(&ssh, &record.endpoint, path, version, &progress).await?;
        } else {
            let prepared = runtime::prepare(
                &ssh,
                &record.endpoint,
                &directory.join("cache/runtime"),
                version,
                record.runtime.as_ref(),
                data_dir,
                &progress,
            )
            .await?;
            store.remember_runtime(&record.id, &prepared).await?;
            record.runtime = Some(prepared);
        }
    }
    let start_service = async |access: &ServerAccess| {
        let program = access
            .service_executable
            .as_deref()
            .ok_or(ClientError::Argument(
                "server is not initialized; run server add with this name",
            ))?;
        let root = access
            .service_root
            .as_deref()
            .ok_or(ClientError::RemoteResponse)?;
        progress(PrepareEvent::Stage(PrepareStage::StartService));
        start::ensure(&ssh, &record.endpoint, program, root).await
    };
    let mut access = store.server_access(&record.id).await?;
    let needs_install = setup
        || access.service_root.is_none()
        || !access
            .service_executable
            .as_deref()
            .is_some_and(|path| path.ends_with(&format!("/{}/remote-codex-server", bundle.sha256)));
    let running = if needs_install {
        None
    } else {
        match start_service(&access).await {
            Err(start::Error::MissingExecutable(_)) => None,
            result => Some(result?),
        }
    };
    let deferred = if let Some(deferred) = running {
        deferred
    } else {
        progress(PrepareEvent::Stage(PrepareStage::InstallService));
        let host = runtime::inspect_host(&ssh, &record.endpoint).await?;
        let root = data_dir.unwrap_or(&host.data_dir);
        let (program, root) =
            deploy::install(&ssh, &record.endpoint, root, bundle, &progress).await?;
        store
            .set_service_installation(&record, &program, &root, snapshot.revision)
            .await?;
        access = store.server_access(&record.id).await?;
        start_service(&access).await?
    };
    let remote = match mode {
        Environment::Connect {
            verify_identity: false,
        } => Remote::attach_with(store, record, access, ssh, false).await?,
        _ => Remote::attach(store, record, access, ssh).await?,
    };
    if deferred {
        remote.mark_deferred_upgrade();
        progress(PrepareEvent::Stage(PrepareStage::UseRunningService));
    }
    Ok(remote)
}
