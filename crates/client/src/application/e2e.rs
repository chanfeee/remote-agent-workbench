use super::{Client, ServiceBundle};
use crate::{ClientError, Result, connection::SshEndpoint};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock, PoisonError},
};

static FIXTURE_BUNDLE_INIT: Mutex<()> = Mutex::new(());
static FIXTURE_BUNDLE: OnceLock<ServiceBundle> = OnceLock::new();
static FIXTURE_SERVERS: Mutex<Option<HashSet<(PathBuf, String)>>> = Mutex::new(None);

fn fixture_server_executable() -> Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name("remote-codex-server"))
}

fn load_service_bundle(executable: &Path) -> Result<ServiceBundle> {
    let bytes = std::fs::read(executable)?;
    let sha256 = format!("{:x}", Sha256::digest(&bytes));
    Ok(ServiceBundle::owned(bytes.into(), sha256))
}

fn desktop_fixture_bundle() -> Result<&'static ServiceBundle> {
    let _init = FIXTURE_BUNDLE_INIT
        .lock()
        .map_err(|_| ClientError::RemoteResponse)?;
    if let Some(bundle) = FIXTURE_BUNDLE.get() {
        return Ok(bundle);
    }
    let bundle = load_service_bundle(&fixture_server_executable()?)?;
    Ok(FIXTURE_BUNDLE.get_or_init(|| bundle))
}

fn register_fixture_server(directory: PathBuf, server_id: String) -> Result<()> {
    FIXTURE_SERVERS
        .lock()
        .map_err(|_| ClientError::RemoteResponse)?
        .get_or_insert_with(HashSet::new)
        .insert((directory, server_id));
    Ok(())
}

pub(super) fn fixture_bundle_for(
    directory: &Path,
    server_id: &str,
) -> Option<&'static ServiceBundle> {
    let servers = FIXTURE_SERVERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if servers
        .as_ref()?
        .contains(&(directory.to_path_buf(), server_id.to_owned()))
    {
        return FIXTURE_BUNDLE.get();
    }
    None
}

impl Client {
    /// Register an already running loopback service for desktop transport tests.
    pub async fn register_desktop_fixture(
        &self,
        run: &Path,
        address: &str,
        codex: Option<&Path>,
        name: Option<&str>,
    ) -> Result<()> {
        let bundle = desktop_fixture_bundle()?;
        let store = &self.0.store;
        let endpoint = SshEndpoint::parse(address, None)?;
        let record = store
            .save_connection(&endpoint, Some(name.unwrap_or("Fixture SSH")))
            .await?;
        // Keep the versioned path expected for an already-provisioned server.
        // The fixture uses the host build of the same service over real OpenSSH.
        let directory = run.join("fixture-ssh").join(&bundle.sha256);
        std::fs::create_dir_all(&directory)?;
        let program = directory.join("remote-codex-server");
        if !program.exists() {
            symlink(fixture_server_executable()?, &program)?;
        }
        let root = run.join("fixture-ssh/service");
        let path = |value: &Path| {
            value
                .to_str()
                .map(str::to_owned)
                .ok_or(ClientError::RemoteResponse)
        };
        if let Some(codex) = codex {
            let revision = store.config_snapshot(&record.id).await?.revision;
            store
                .set_many_config(
                    &record.id,
                    &[("execution.codex_path".into(), path(codex)?)],
                    revision,
                )
                .await?;
        }
        let revision = store.config_snapshot(&record.id).await?.revision;
        store
            .set_service_installation(&record, &path(&program)?, &path(&root)?, revision)
            .await?;
        register_fixture_server(self.0.directory.clone(), record.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_bundle_uses_the_executable_sha256() -> Result<()> {
        let executable = tempfile::NamedTempFile::new()?;
        std::fs::write(executable.path(), b"abc")?;
        let bundle = load_service_bundle(executable.path())?;
        assert_eq!(
            bundle.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        Ok(())
    }

    #[test]
    fn fixture_bundle_requires_a_registered_directory_and_server() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let server_id = "fixture-server";
        FIXTURE_BUNDLE.get_or_init(ServiceBundle::default);

        assert!(fixture_bundle_for(directory.path(), server_id).is_none());
        register_fixture_server(directory.path().to_path_buf(), server_id.into())?;
        assert!(fixture_bundle_for(directory.path(), server_id).is_some());
        assert!(fixture_bundle_for(directory.path(), "other-server").is_none());
        assert!(fixture_bundle_for(&directory.path().join("other"), server_id).is_none());
        Ok(())
    }
}
