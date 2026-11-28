use crate::{ClientError, Result, connection::SshEndpoint};
use remote_codex_core::config::SshKerberos;
use std::{
    io::Cursor,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWriteExt};

#[cfg(unix)]
mod askpass;
#[cfg(any(windows, test))]
mod authentication_flow;
mod capture;
pub(crate) mod credentials;
mod diagnostics;
pub(crate) mod interaction;
#[cfg(unix)]
mod master;
mod process;
pub(crate) mod target;
mod transfer;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

pub(crate) use process::{Reader, SshProcess, Writer};

pub(crate) const INSTALL_LOCK: &str = include_str!("ssh/install_lock.sh");
pub(crate) const SYNC_PATH: &str = include_str!("ssh/sync_path.sh");

#[cfg(all(test, unix))]
tokio::task_local! {
    pub(crate) static TEST_SSH: PathBuf;
}

#[cfg(all(test, unix))]
pub(crate) fn test_executable(path: &Path, source: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, source)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

pub(crate) struct SshTransport {
    options: ConnectOptions,
    closed: AtomicBool,
    #[cfg(unix)]
    socket_dir: tempfile::TempDir,
    #[cfg(unix)]
    master: tokio::sync::Mutex<master::Master>,
    #[cfg(windows)]
    native: windows::Connection,
}

#[derive(Clone, Default)]
pub(crate) struct ConnectOptions {
    pub(crate) interaction: Option<interaction::AuthenticationHandler>,
    pub(crate) config: Option<PathBuf>,
    pub(crate) identity_file: Option<PathBuf>,
    pub(crate) batch: bool,
    pub(crate) credentials: Option<credentials::Credentials>,
    pub(crate) verify_identity_only: bool,
    pub(crate) kerberos: SshKerberos,
}

impl ConnectOptions {
    async fn for_reconnect(&self, interactive: bool, silent: bool) -> Result<Self> {
        let mut options = self.clone();
        if !options.verify_identity_only
            && let Some(credentials) = &options.credentials
        {
            options.kerberos = credentials.ssh_kerberos().await?;
        }
        options.batch = !interactive;
        if silent {
            options.interaction = None;
        } else if options.interaction.is_none() {
            options.interaction = interaction::current();
        }
        Ok(options)
    }
}

impl SshTransport {
    pub(crate) fn saved_credentials(&mut self, store: &crate::store::LocalStore, server: &str) {
        self.options.credentials = Some(credentials::Credentials::saved(store, server));
    }

    pub(crate) async fn script(&self, endpoint: &SshEndpoint, script: &str) -> Result<String> {
        self.run(endpoint, "sh -s", Cursor::new(script.as_bytes()), |_| {})
            .await
    }

    pub(crate) async fn upload(
        &self,
        endpoint: &SshEndpoint,
        source: &Path,
        destination: &str,
        progress: impl Fn(u64, u64),
    ) -> Result<()> {
        let command = format!("umask 077; set -C; cat > {}", quote(destination)?);
        let file = tokio::fs::File::open(source).await?;
        let total = file.metadata().await?.len();
        self.run(endpoint, &command, file, |bytes| progress(bytes, total))
            .await?;
        Ok(())
    }

    async fn run(
        &self,
        endpoint: &SshEndpoint,
        remote_command: &str,
        input: impl AsyncRead + Unpin,
        progress: impl Fn(u64),
    ) -> Result<String> {
        let mut process = self.execute(endpoint, remote_command).await?;
        let mut stdin = process.stdin.take().ok_or(ClientError::RemoteResponse)?;
        let stdout = process.stdout.take().ok_or(ClientError::RemoteResponse)?;
        let stderr = process.stderr.take().ok_or(ClientError::RemoteResponse)?;
        let operation = async {
            let send = async {
                transfer::copy_with_progress(input, &mut stdin, progress).await?;
                stdin.shutdown().await?;
                // A Unix child pipe only delivers EOF when its writer is dropped.
                drop(stdin);
                Result::Ok(())
            };
            let (_, output, diagnostic) =
                tokio::try_join!(send, capture::bounded(stdout), capture::bounded(stderr))?;
            let code = process.wait().await?;
            if code != 0 {
                return Err(ClientError::Ssh(code));
            }
            if !diagnostic.is_empty() {
                eprint!("{}", String::from_utf8_lossy(&diagnostic));
            }
            String::from_utf8(output).map_err(|_| ClientError::RemoteResponse)
        };
        tokio::time::timeout(Duration::from_secs(300), operation)
            .await
            .map_err(|_| ClientError::Timeout)?
    }
}

#[cfg(unix)]
fn base_command(options: &ConnectOptions, endpoint: &SshEndpoint) -> tokio::process::Command {
    ssh_command(options, endpoint, ssh_home().as_deref())
}

fn ssh_home() -> Option<PathBuf> {
    std::env::var_os("REMOTE_CODEX_SSH_HOME").map(PathBuf::from)
}

#[cfg(unix)]
fn ssh_command(
    options: &ConnectOptions,
    endpoint: &SshEndpoint,
    profile: Option<&Path>,
) -> tokio::process::Command {
    #[cfg(all(test, unix))]
    let program = TEST_SSH
        .try_with(PathBuf::clone)
        .unwrap_or_else(|_| "ssh".into());
    #[cfg(not(test))]
    let program = "ssh";
    let mut command = tokio::process::Command::new(program);
    command.args([
        "-T",
        "-o",
        "ConnectTimeout=15",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=4",
        "-o",
        "StrictHostKeyChecking=ask",
        "-o",
        "ForwardAgent=no",
    ]);
    let profile_ssh = profile.map(|home| home.join(".ssh"));
    let config = options
        .config
        .clone()
        .or_else(|| profile_ssh.as_ref().map(|ssh| ssh.join("config")));
    if let Some(config) = config {
        command.arg("-F").arg(config);
    }
    if let Some(ssh) = profile_ssh {
        command
            .args([
                "-o",
                "GlobalKnownHostsFile=none",
                "-o",
                "IdentityAgent=none",
                "-o",
                "IdentityFile=none",
                "-o",
                "AddKeysToAgent=no",
            ])
            .arg("-o")
            .arg(format!(
                "UserKnownHostsFile={}",
                ssh.join("known_hosts").display()
            ));
        #[cfg(target_os = "macos")]
        command.args(["-o", "IgnoreUnknown=UseKeychain", "-o", "UseKeychain=no"]);
    }
    if options.batch && options.credentials.is_none() {
        command.args(["-o", "BatchMode=yes"]);
    }
    if !options.verify_identity_only {
        let delegation = match options.kerberos {
            SshKerberos::Auto => None,
            SshKerberos::Authenticate => Some("GSSAPIDelegateCredentials=no"),
            SshKerberos::Delegate => Some("GSSAPIDelegateCredentials=yes"),
        };
        if let Some(delegation) = delegation {
            command.args(["-o", "GSSAPIAuthentication=yes", "-o", delegation]);
        }
    }
    if let Some(identity) = &options.identity_file {
        if options.verify_identity_only {
            command.args([
                "-o",
                "PreferredAuthentications=publickey,keyboard-interactive",
                "-o",
                "PubkeyAuthentication=yes",
                "-o",
                "PasswordAuthentication=no",
                "-o",
                "IdentityAgent=none",
                "-o",
                "FingerprintHash=sha256",
            ]);
        }
        command
            .arg("-i")
            .arg(identity)
            .args(["-o", "IdentitiesOnly=yes"]);
    }
    if let Some(port) = endpoint.port() {
        command.arg("-p").arg(port.to_string());
    }
    if let Some(user) = endpoint.user() {
        command.arg("-l").arg(user);
    }
    command
}

/// POSIX shell literal; values are never evaluated as shell source.
pub(crate) fn quote(value: &str) -> Result<String> {
    if value.contains('\0') {
        return Err(ClientError::RemoteResponse);
    }
    Ok(format!("'{}'", value.replace('\'', "'\"'\"'")))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn kerberos_flags_match_the_mode_and_skip_identity_verification() -> Result<()> {
        let endpoint = SshEndpoint::parse("fixture.invalid", None)?;
        for (kerberos, expected) in [
            (SshKerberos::Auto, vec![]),
            (
                SshKerberos::Authenticate,
                vec!["GSSAPIAuthentication=yes", "GSSAPIDelegateCredentials=no"],
            ),
            (
                SshKerberos::Delegate,
                vec!["GSSAPIAuthentication=yes", "GSSAPIDelegateCredentials=yes"],
            ),
        ] {
            for verify_identity_only in [false, true] {
                let options = ConnectOptions {
                    identity_file: Some(PathBuf::from("candidate")),
                    kerberos,
                    verify_identity_only,
                    ..Default::default()
                };
                let command = ssh_command(&options, &endpoint, None);
                let flags: Vec<_> = command
                    .as_std()
                    .get_args()
                    .filter_map(|arg| arg.to_str().filter(|text| text.starts_with("GSSAPI")))
                    .collect();
                assert_eq!(
                    flags,
                    if verify_identity_only {
                        &[]
                    } else {
                        expected.as_slice()
                    }
                );
            }
        }
        Ok(())
    }

    #[test]
    fn candidate_identity_verification_selects_public_key_authentication() -> Result<()> {
        let endpoint = SshEndpoint::parse("fixture.invalid", None)?;
        for verify_identity_only in [false, true] {
            let options = ConnectOptions {
                identity_file: Some(PathBuf::from("candidate")),
                verify_identity_only,
                ..Default::default()
            };
            let command = ssh_command(&options, &endpoint, None);
            let args: Vec<_> = command.as_std().get_args().collect();
            for option in [
                "PreferredAuthentications=publickey,keyboard-interactive",
                "PubkeyAuthentication=yes",
                "PasswordAuthentication=no",
                "IdentityAgent=none",
                "FingerprintHash=sha256",
            ] {
                assert_eq!(
                    args.contains(&std::ffi::OsStr::new(option)),
                    verify_identity_only
                );
            }
            assert!(!args.contains(&std::ffi::OsStr::new("KbdInteractiveAuthentication=no")));
        }
        Ok(())
    }

    #[tokio::test]
    async fn development_ssh_resolves_its_own_alias_host_keys_and_identity() -> Result<()> {
        let profile = tempfile::Builder::new().prefix("raw dev ").tempdir()?;
        let ssh = profile.path().join(".ssh");
        std::fs::create_dir(&ssh)?;
        let identity = ssh.join("dev_key");
        std::fs::write(
            ssh.join("config"),
            format!(
                "Host fixture\n  HostName dev.example.invalid\n  IdentityFile \"{}\"\n",
                identity.display()
            ),
        )?;
        let endpoint = SshEndpoint::parse("fixture", None)?;
        let options = ConnectOptions {
            kerberos: SshKerberos::Delegate,
            ..Default::default()
        };
        let output = ssh_command(&options, &endpoint, Some(profile.path()))
            .args(["-G", "--", endpoint.host()])
            .output()
            .await?;
        assert!(output.status.success(), "{:?}", output.stderr);
        let config = String::from_utf8(output.stdout).map_err(|_| ClientError::RemoteResponse)?;
        assert!(
            config
                .lines()
                .any(|line| line == "hostname dev.example.invalid")
        );
        assert!(config.lines().any(|line| line == "identityagent none"));
        assert!(
            config
                .lines()
                .any(|line| line == "gssapiauthentication yes")
        );
        assert!(
            config
                .lines()
                .any(|line| line == "gssapidelegatecredentials yes")
        );
        assert!(
            config
                .lines()
                .any(|line| line == "globalknownhostsfile none")
        );
        assert_eq!(
            config
                .lines()
                .filter_map(|line| line.strip_prefix("identityfile "))
                .collect::<Vec<_>>(),
            ["none", &identity.to_string_lossy()]
        );
        assert!(config.lines().any(
            |line| line == format!("userknownhostsfile {}", ssh.join("known_hosts").display())
        ));
        Ok(())
    }
}
