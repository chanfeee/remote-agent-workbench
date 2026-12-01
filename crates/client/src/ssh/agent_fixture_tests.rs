use super::*;
use std::{
    net::TcpListener,
    process::{Command as StdCommand, Stdio},
    time::{Duration, Instant},
};

const SSH_AGENT: &str = "/usr/bin/ssh-agent";
const SSH_ADD: &str = "/usr/bin/ssh-add";
const SSH_KEYGEN: &str = "/usr/bin/ssh-keygen";
const SSHD: &str = "/usr/sbin/sshd";

#[tokio::test]
#[ignore = "requires an explicitly configured disposable macOS SSH fixture guest"]
async fn agent_only_identity_connects_and_reconnects_with_an_alias() -> Result<()> {
    assert_eq!(
        std::env::var("RAW_ISOLATED_MACOS_SSH_FIXTURE").as_deref(),
        Ok("1"),
        "run only in a disposable macOS guest with a fixture user account"
    );
    assert!(
        ssh_home().is_none(),
        "the fixture provides its own OpenSSH config"
    );
    let user = nix::unistd::User::from_uid(nix::unistd::geteuid())
        .map_err(std::io::Error::from)?
        .ok_or(ClientError::Argument("SSH fixture user is unavailable"))?;
    assert!(
        !user.name.is_empty()
            && user
                .name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'),
        "the disposable fixture account must have a simple username"
    );
    let root = tempfile::Builder::new()
        .prefix("sshfx-")
        .tempdir_in("/tmp")?;
    let ssh_dir = root.path().join("ssh");
    std::fs::create_dir(&ssh_dir)?;

    let host_key = root.path().join("host");
    let identity = root.path().join("agent-only");
    generate_key(&host_key)?;
    generate_key(&identity)?;

    let agent_socket = root.path().join("agent.sock");
    let mut agent = tokio::process::Command::new(SSH_AGENT)
        .args(["-D", "-a"])
        .arg(&agent_socket)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    wait_for_socket(&mut agent, &agent_socket).await?;

    let added = StdCommand::new(SSH_ADD)
        .env_clear()
        .env("SSH_AUTH_SOCK", &agent_socket)
        .env("HOME", root.path())
        .arg(&identity)
        .output()?;
    assert!(
        added.status.success(),
        "{}",
        String::from_utf8_lossy(&added.stderr)
    );

    let port = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
    let authorized_keys = root.path().join("authorized_keys");
    std::fs::copy(identity.with_extension("pub"), &authorized_keys)?;
    std::fs::remove_file(&identity)?;
    let known_hosts = ssh_dir.join("known_hosts");
    let host_public = std::fs::read_to_string(host_key.with_extension("pub"))?;
    std::fs::write(&known_hosts, format!("[127.0.0.1]:{port} {host_public}"))?;

    let ssh_config = ssh_dir.join("config");
    std::fs::write(
        &ssh_config,
        format!(
            "Host fixture\n  HostName 127.0.0.1\n  Port {port}\n  User {}\n  IdentityFile none\n  IdentityAgent \"{}\"\n  GlobalKnownHostsFile none\n  UserKnownHostsFile \"{}\"\n",
            user.name,
            agent_socket.display(),
            known_hosts.display(),
        ),
    )?;

    let server_config = root.path().join("sshd_config");
    std::fs::write(
        &server_config,
        format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey \"{}\"\nPidFile \"{}\"\nAuthorizedKeysFile \"{}\"\nStrictModes no\nUsePAM no\nPermitRootLogin no\nAllowUsers {}\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nPubkeyAuthentication yes\nAuthenticationMethods publickey\nPrintMotd no\nPermitTTY no\nPermitUserEnvironment no\nPermitUserRC no\nDisableForwarding yes\nSetEnv HOME={} ZDOTDIR={} XDG_CONFIG_HOME={}\n",
            host_key.display(),
            root.path().join("sshd.pid").display(),
            authorized_keys.display(),
            user.name,
            root.path().display(),
            root.path().display(),
            root.path().display(),
        ),
    )?;

    let validation = StdCommand::new(SSHD)
        .env_clear()
        .args(["-t", "-f"])
        .arg(&server_config)
        .output()?;
    assert!(
        validation.status.success(),
        "{}",
        String::from_utf8_lossy(&validation.stderr)
    );

    let server_log_path = root.path().join("sshd.log");
    let server_log = std::fs::File::create(&server_log_path)?;
    let mut server = tokio::process::Command::new(SSHD)
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .args(["-D", "-e", "-f"])
        .arg(&server_config)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(server_log))
        .kill_on_drop(true)
        .spawn()?;
    wait_for_listener(&mut server, port, &server_log_path).await?;

    let endpoint = SshEndpoint::parse("fixture", None)?;
    let options = ConnectOptions {
        config: Some(ssh_config),
        batch: true,
        ..Default::default()
    };
    let program = root.path().join("ssh-wrapper");
    test_executable(
        &program,
        "#!/bin/sh\nexec /usr/bin/env -i HOME=\"${0%/*}\" PATH=/usr/bin:/bin /usr/bin/ssh \"$@\"\n",
    )?;
    TEST_SSH
        .scope(program, async {
            let transport = SshTransport::connect_with(options, &endpoint).await?;
            assert_eq!(
                transport
                    .script(&endpoint, "printf 'agent-only connection\\n'\n")
                    .await?,
                "agent-only connection\n"
            );

            {
                let mut master = transport.master.lock().await;
                master.stop().await?;
                assert!(!master.alive()?);
            }
            transport.ensure_connected(&endpoint, false).await?;
            assert_eq!(
                transport
                    .script(&endpoint, "printf 'agent-only reconnect\\n'\n")
                    .await?,
                "agent-only reconnect\n"
            );
            transport.close().await
        })
        .await
}

fn generate_key(path: &Path) -> Result<()> {
    let output = StdCommand::new(SSH_KEYGEN)
        .env_clear()
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "fixture", "-f"])
        .arg(path)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

async fn wait_for_socket(agent: &mut tokio::process::Child, socket: &Path) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if socket.exists() {
            return Ok(());
        }
        assert!(
            agent.try_wait()?.is_none(),
            "ssh-agent exited before opening its socket"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(socket.exists(), "ssh-agent did not open its fixture socket");
    Ok(())
}

async fn wait_for_listener(
    server: &mut tokio::process::Child,
    port: u16,
    log_path: &Path,
) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(status) = server.try_wait()? {
            let log = std::fs::read_to_string(log_path).unwrap_or_default();
            return Err(std::io::Error::other(format!(
                "sshd exited during fixture startup with {status}: {log}"
            ))
            .into());
        }
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let log = std::fs::read_to_string(log_path).unwrap_or_default();
    Err(std::io::Error::other(format!("sshd did not listen on the fixture port: {log}")).into())
}
