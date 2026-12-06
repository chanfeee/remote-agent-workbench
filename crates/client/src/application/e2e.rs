use super::{Client, ServiceBundle};
use crate::{ClientError, Result, connection::SshEndpoint};
use sha2::{Digest, Sha256};
use std::{
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::Mutex,
};

fn fixture_server_executable() -> Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name("remote-codex-server"))
}

fn load_service_bundle(executable: &Path) -> Result<ServiceBundle> {
    let bytes = std::fs::read(executable)?;
    let sha256 = format!("{:x}", Sha256::digest(&bytes));
    Ok(ServiceBundle::owned(bytes.into(), sha256))
}

impl ServiceBundle {
    /// Load the host service executable built alongside the desktop E2E app.
    pub fn desktop_fixture() -> Result<Self> {
        static BUNDLE: Mutex<Option<ServiceBundle>> = Mutex::new(None);
        let mut bundle = BUNDLE.lock().map_err(|_| ClientError::RemoteResponse)?;
        if let Some(bundle) = bundle.as_ref() {
            return Ok(bundle.clone());
        }
        let loaded = load_service_bundle(&fixture_server_executable()?)?;
        *bundle = Some(loaded.clone());
        Ok(loaded)
    }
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
        let store = &self.0.store;
        let endpoint = SshEndpoint::parse(address, None)?;
        let record = store
            .save_connection(&endpoint, Some(name.unwrap_or("Fixture SSH")))
            .await?;
        // Keep the versioned path expected for an already-provisioned server.
        // The fixture uses the host build of the same service over real OpenSSH.
        let directory = run.join("fixture-ssh").join(&self.0.options.service.sha256);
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
            .await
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
}
