use super::*;
use crate::ssh::credentials::Credentials;
use crate::ssh::interaction::{AuthenticationHandler, AuthenticationKind, AuthenticationPrompt};
use base64::Engine;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
};

pub(super) async fn prepare(
    options: &ConnectOptions,
    endpoint: &SshEndpoint,
    command: &mut Command,
    handler: AuthenticationHandler,
) -> Result<Askpass> {
    if let Some(credentials) = &options.credentials
        && let Some((target, password)) = credentials.resolve(options, endpoint).await?
    {
        return install(&target, Some((credentials, password)), command, handler);
    }
    let target = Target::resolve(options, endpoint).await?;
    install(&target, None, command, handler)
}

pub(super) fn install(
    target: &Target,
    credential: Option<(&Credentials, Zeroizing<String>)>,
    command: &mut Command,
    handler: AuthenticationHandler,
) -> Result<Askpass> {
    let expected = target.password_prompt();
    let password_only = credential
        .as_ref()
        .is_some_and(|(credentials, _)| credentials.is_pending());
    let mut saved = credential.map(|(_, password)| password);
    let has_saved_password = saved.is_some();
    let directory = tempfile::Builder::new()
        .prefix("rc-gui-auth-")
        .tempdir_in("/tmp")?;
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))?;
    let token = uuid::Uuid::new_v4().to_string();
    let listener = UnixListener::bind(directory.path().join("prompt"))?;
    let broker_token = token.clone();
    let target_label = target.binding()?;
    let saved_password_used = Arc::new(AtomicBool::new(false));
    let delivered = saved_password_used.clone();
    let broker = broker::Broker::task(tokio::spawn(async move {
        for _ in 0..8 {
            let attempt = async {
                let (mut stream, _) = listener.accept().await?;
                if stream.peer_cred()?.uid() != nix::unistd::geteuid().as_raw() {
                    return std::io::Result::Ok(None);
                }
                let mut request = String::new();
                let mut reader = BufReader::new((&mut stream).take(16384));
                reader.read_line(&mut request).await?;
                if request.trim_end() != broker_token {
                    return Ok(None);
                }
                request.clear();
                reader.read_line(&mut request).await?;
                drop(reader);
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(request.trim())
                    .map_err(std::io::Error::other)?;
                let message = String::from_utf8_lossy(&bytes).into_owned();
                if message.is_empty() {
                    return Ok(None);
                }
                let kind = if message.ends_with(
                    "Are you sure you want to continue connecting (yes/no/[fingerprint])? ",
                ) {
                    AuthenticationKind::HostKey
                } else if message.starts_with("Enter passphrase for key '") {
                    AuthenticationKind::Passphrase
                } else if message == expected {
                    AuthenticationKind::Password
                } else {
                    AuthenticationKind::Challenge
                };
                let use_saved = matches!(kind, AuthenticationKind::Password) && saved.is_some();
                let answer = if use_saved {
                    saved.take()
                } else {
                    let host = matches!(kind, AuthenticationKind::HostKey);
                    let answer = handler(AuthenticationPrompt {
                        target: target_label.clone(),
                        kind,
                        message,
                    })
                    .await
                    .map_err(std::io::Error::other)?;
                    if host {
                        answer.filter(|a| a.as_str() == "yes")
                    } else {
                        answer
                    }
                };
                let Some(answer) = answer else {
                    return Ok(Some(stream));
                };
                if answer.contains(['\n', '\r', '\0']) || answer.len() > 4096 {
                    return Ok(None);
                }
                stream.write_all(b"OK\n").await?;
                stream.write_all(answer.as_bytes()).await?;
                stream.write_all(b"\n").await?;
                if use_saved {
                    delivered.store(true, Ordering::Release);
                }
                stream.shutdown().await?;
                Ok(None)
            };
            match tokio::time::timeout(std::time::Duration::from_secs(180), attempt).await {
                Ok(Ok(Some(mut stream))) => {
                    drop(listener);
                    let _ = stream.shutdown().await;
                    break;
                }
                Err(_) => break,
                Ok(_) => {}
            }
        }
    }));
    let script = format!(
        "#!/bin/sh\nset -eu\nRC_ROOT={}\nRC_TOKEN={}\n{}",
        quote(directory.path().to_str().ok_or(ClientError::PrivatePath)?)?,
        quote(&token)?,
        include_str!("graphical.sh")
    );
    let path = directory.path().join("askpass");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&path)?
        .write_all(script.as_bytes())?;
    command
        .env("SSH_ASKPASS", path)
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env_remove("SSH_ASKPASS_PROMPT")
        .args(["-o", "BatchMode=no"]);
    if has_saved_password {
        target.pin(command);
        command.args(["-o", "NumberOfPasswordPrompts=1"]);
    }
    if password_only {
        command.args([
            "-o",
            "PreferredAuthentications=password",
            "-o",
            "PasswordAuthentication=yes",
        ]);
    }
    Ok(Askpass {
        _broker: broker,
        directory,
        saved_password_used,
    })
}
