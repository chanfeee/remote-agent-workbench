pub(crate) mod authentication;
mod deploy;
mod prepare;
pub(crate) mod start;
pub(crate) mod status;

use crate::{
    Result,
    config::{ConfigInput, ConfigLayer},
    connection::SshEndpoint,
    progress::{PrepareEvent, PrepareStage},
    remote::Remote,
    ssh::{ConnectOptions, SshTransport},
    store::LocalStore,
};
use std::path::{Path, PathBuf};

pub(crate) struct ServerBundle<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) sha256: &'a str,
}

pub(crate) struct AddServer<'a> {
    pub(crate) name: &'a str,
    pub(crate) codex_version: &'a str,
    pub(crate) address: &'a str,
    pub(crate) port: Option<u16>,
    pub(crate) settings: &'a [(String, String)],
    pub(crate) ssh_config: Option<PathBuf>,
    pub(crate) interactive: bool,
    pub(crate) use_saved_passwords: bool,
    pub(crate) password: Option<zeroize::Zeroizing<String>>,
}

/// Prepare a saved environment, including retries after incomplete initialization.
#[expect(
    clippy::too_many_arguments,
    reason = "SSH and identity policies are independent"
)]
pub(crate) async fn ensure(
    store: &LocalStore,
    record: crate::store::ConnectionRecord,
    ssh_config: Option<PathBuf>,
    interactive: bool,
    use_saved_passwords: bool,
    verify_identity: bool,
    bundle: ServerBundle<'_>,
    progress: impl Fn(PrepareEvent),
) -> Result<Remote> {
    let access = store.server_access(&record.id).await?;
    progress(PrepareEvent::Stage(PrepareStage::ConnectSsh));
    let ssh = SshTransport::connect_with(
        ConnectOptions {
            interaction: crate::ssh::interaction::current(),
            config: ssh_config.or(access.ssh_config),
            batch: !interactive,
            credentials: use_saved_passwords
                .then(|| crate::ssh::credentials::Credentials::saved(store, &record.id)),
            ..Default::default()
        }
        .for_server(store, &record.id)
        .await?,
        &record.endpoint,
    )
    .await?;
    prepare::environment(
        store,
        record,
        ssh,
        bundle,
        prepare::Environment::Connect { verify_identity },
        progress,
    )
    .await
}

pub(crate) async fn add(
    store: &LocalStore,
    directory: &Path,
    request: AddServer<'_>,
    bundle: ServerBundle<'_>,
    progress: impl Fn(PrepareEvent),
) -> Result<Remote> {
    let endpoint = SshEndpoint::parse(request.address, request.port)?;
    if let Some(password) = &request.password {
        crate::credentials::validate_password(password)?;
    }
    let mut validated = ConfigLayer::new();
    for (key, value) in request.settings {
        validated.set(key, ConfigInput::Plain(value))?;
    }
    let record = store.save_connection(&endpoint, Some(request.name)).await?;
    let revision = store.config_snapshot(&record.id).await?.revision;
    store
        .set_many_config(&record.id, request.settings, revision)
        .await?;
    let config = request
        .ssh_config
        .map(|path| path.canonicalize())
        .transpose()?;
    store.set_ssh_options(&record.id, config.as_deref()).await?;
    let access = store.server_access(&record.id).await?;
    progress(PrepareEvent::Stage(PrepareStage::ConnectSsh));
    let ssh = authentication::connect(
        store,
        &record,
        ConnectOptions {
            interaction: crate::ssh::interaction::current(),
            config: access.ssh_config,
            batch: !request.interactive,
            credentials: request
                .use_saved_passwords
                .then(|| crate::ssh::credentials::Credentials::saved(store, &record.id)),
            ..Default::default()
        }
        .for_server(store, &record.id)
        .await?,
        request.password,
    )
    .await?;
    let record = store.connection_by_id(&record.id).await?;
    prepare::environment(
        store,
        record,
        ssh,
        bundle,
        prepare::Environment::Setup {
            directory,
            version: request.codex_version,
        },
        progress,
    )
    .await
}
