use super::*;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};
const RESPONSE_LIMIT: u64 = 1024 * 1024;

pub(super) async fn request(program: &Path, scope: Option<&str>, action: Value) -> Result<Value> {
    if !program.is_absolute() || !program.is_file() {
        return Err(ClientError::Argument(
            "The configured desktop host executable is unavailable.",
        ));
    }
    let request = serde_json::to_vec(&json!({"version":1,"scope":scope,"request":action}))?;
    let mut command = Command::new(program);
    command
        .arg("--raw-composer-stdio")
        .env_clear()
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // Support script interpreters and Windows process startup without forwarding account credentials.
    for key in ["PATH", "SystemRoot", "WINDIR", "TMPDIR", "TEMP", "TMP"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let deadline = if action["action"] == "send" { 120 } else { 20 };
    tokio::time::timeout(Duration::from_secs(deadline), async {
        let mut child = command.spawn()?;
        let mut stdin = child.stdin.take().ok_or(ClientError::RemoteResponse)?;
        stdin.write_all(&request).await?;
        drop(stdin);
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .ok_or(ClientError::RemoteResponse)?
            .take(RESPONSE_LIMIT + 1)
            .read_to_end(&mut bytes)
            .await?;
        if bytes.len() as u64 > RESPONSE_LIMIT {
            return Err(ClientError::Argument("Desktop host response is too large."));
        }
        if !child.wait().await?.success() {
            return Err(ClientError::Argument(
                "The desktop host exited before acknowledging the request.",
            ));
        }
        let response: Value = serde_json::from_slice(&bytes)?;
        if response["version"] != 1 {
            return Err(ClientError::Argument(
                "Unsupported desktop host protocol version.",
            ));
        }
        if let Some(error) = response["error"].as_str() {
            return Err(remote_codex_protocol::Fault::new(
                "DESKTOP_HOST",
                &error.chars().take(512).collect::<String>(),
            )
            .into());
        }
        response
            .get("result")
            .cloned()
            .ok_or(ClientError::RemoteResponse)
    })
    .await
    .map_err(|_| ClientError::Argument("Desktop host timed out. Check the host before retrying."))?
}
