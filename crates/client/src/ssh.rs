use crate::{ClientError, Result, connection::SshEndpoint};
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

pub(crate) use diagnostics::{startup_fault_message, startup_stderr_summary};
pub(crate) use process::{Reader, SshProcess, Writer};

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
    pub(crate) batch: bool,
    pub(crate) credentials: Option<credentials::Credentials>,
}

/// A nonblocking probe can be inconclusive while an SSH operation owns its handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SshHealth {
    Healthy,
    Busy,
    Unhealthy,
}

impl ConnectOptions {
    fn for_reconnect(&self, interactive: bool, silent: bool) -> Self {
        let mut options = self.clone();
        options.batch = !interactive;
        if silent {
            options.interaction = None;
        } else if options.interaction.is_none() {
            options.interaction = interaction::current();
        }
        options
    }
}

impl SshTransport {
    /// Cache reuse requires a positive health result; an inconclusive probe is not enough.
    pub(crate) fn healthy(&self) -> bool {
        self.health() == SshHealth::Healthy
    }

    /// Open a separate SSH connection using this transport's saved target and
    /// authentication options. This leaves the shared transport and its master
    /// untouched, so one session can probe an execution route independently.
    pub(crate) async fn fresh_connection(
        &self,
        endpoint: &SshEndpoint,
        interactive: bool,
    ) -> Result<Self> {
        if self.closed.load(std::sync::atomic::Ordering::Acquire) {
            return Err(ClientError::Argument("SSH transport is closed"));
        }
        Self::connect_with(self.options.for_reconnect(interactive, false), endpoint).await
    }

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
                return Err(diagnostics::operation_error(code, &diagnostic));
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

    #[cfg(unix)]
    #[tokio::test]
    async fn fresh_connection_preserves_target_options_and_uses_a_separate_master() -> Result<()> {
        let root = tempfile::Builder::new()
            .prefix("raw-ssh-route-")
            .tempdir()?;
        let program = root.path().join("fake-ssh");
        test_executable(
            &program,
            r#"#!/bin/sh
set -eu
printf '%s\n' "$*" >> "${0%/*}/calls"
socket=
master=0
while test "$#" -gt 0; do
    case "$1" in
        -S) socket=$2; shift 2 ;;
        -M) master=1; shift ;;
        --) shift; break ;;
        *) shift ;;
    esac
done
if test "$master" = 1; then
    : > "$socket"
    exec /bin/sleep 60
fi
exit 0
"#,
        )?;
        let config = root.path().join("ssh_config");
        std::fs::write(
            &config,
            "Host fixture\n  HostName fixture.invalid\n  IdentityFile /tmp/fixture-key\n",
        )?;
        let endpoint = SshEndpoint::parse("tester@fixture", Some(2222))?;
        let options = ConnectOptions {
            config: Some(config.clone()),
            batch: true,
            ..Default::default()
        };

        TEST_SSH
            .scope(program, async {
                let original = SshTransport::connect_with(options, &endpoint).await?;
                let fresh = original.fresh_connection(&endpoint, false).await?;

                assert_ne!(original.socket_dir.path(), fresh.socket_dir.path());
                assert_eq!(original.health(), SshHealth::Healthy);
                assert_eq!(fresh.health(), SshHealth::Healthy);

                let calls = std::fs::read_to_string(root.path().join("calls"))?;
                let calls: Vec<_> = calls.lines().collect();
                assert_eq!(calls.len(), 2);
                for call in calls {
                    assert!(call.contains(&format!("-F {}", config.display())));
                    assert!(call.contains("-p 2222"));
                    assert!(call.contains("-l tester"));
                    assert!(call.contains("-- fixture"));
                }

                fresh.shutdown().await?;
                original.shutdown().await?;
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn isolated_ssh_profile_resolves_its_alias_host_keys_and_identity() -> Result<()> {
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
        let output = TEST_SSH
            .scope("/usr/bin/ssh".into(), async {
                ssh_command(&ConnectOptions::default(), &endpoint, Some(profile.path()))
                    .env_clear()
                    .env("HOME", profile.path())
                    .args(["-G", "--", endpoint.host()])
                    .output()
                    .await
            })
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

    #[tokio::test]
    async fn default_ssh_uses_terminal_alias_identity_agent_and_kerberos_settings() -> Result<()> {
        let home = tempfile::Builder::new().prefix("raw ssh home ").tempdir()?;
        let ssh = home.path().join(".ssh");
        std::fs::create_dir(&ssh)?;
        let identity = ssh.join("identity");
        std::fs::write(
            ssh.join("config"),
            format!(
                "Host fixture\n  HostName fixture.example.invalid\n  IdentityFile \"{}\"\n  IdentityAgent SSH_AUTH_SOCK\n  GSSAPIAuthentication yes\n",
                identity.display()
            ),
        )?;
        let endpoint = SshEndpoint::parse("fixture", None)?;
        let options = ConnectOptions {
            config: Some(ssh.join("config")),
            ..Default::default()
        };
        let output = TEST_SSH
            .scope("/usr/bin/ssh".into(), async {
                ssh_command(&options, &endpoint, None)
                    .env_clear()
                    .env("HOME", home.path())
                    .env("SSH_AUTH_SOCK", ssh.join("fixture-agent.sock"))
                    .args(["-G", "--", endpoint.host()])
                    .output()
                    .await
            })
            .await?;
        assert!(output.status.success(), "{:?}", output.stderr);
        let config = String::from_utf8(output.stdout).map_err(|_| ClientError::RemoteResponse)?;
        assert!(
            config
                .lines()
                .any(|line| line == "hostname fixture.example.invalid")
        );
        assert!(
            config
                .lines()
                .any(|line| line == format!("identityfile {}", identity.display()))
        );
        assert!(
            config
                .lines()
                .any(|line| line == "identityagent SSH_AUTH_SOCK")
        );
        assert!(
            config
                .lines()
                .any(|line| line == "gssapiauthentication yes")
        );

        let default_command = ssh_command(&ConnectOptions::default(), &endpoint, None);
        let default_args = default_command
            .as_std()
            .get_args()
            .filter_map(|argument| argument.to_str())
            .collect::<Vec<_>>();
        assert!(!default_args.contains(&"-F"));
        assert!(!default_args.contains(&"IdentityAgent=none"));
        assert!(!default_args.contains(&"IdentityFile=none"));
        Ok(())
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "ssh/agent_fixture_tests.rs"]
mod agent_fixture_tests;
