use super::{END, MAX_SHELL_OUTPUT, START};
use nix::{
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use std::{
    io,
    process::{ExitStatus, Stdio},
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
};

const MAX_SHELL_STDERR: usize = 4 * 1024;

// Dropping a cancelled probe must also stop the shell's subprocesses.
pub(super) struct ProbeGroup(pub(super) Option<Pid>);

impl Drop for ProbeGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            let _ = killpg(pid, Signal::SIGKILL);
        }
    }
}

pub(super) async fn capture(mut command: Command, timeout: Duration) -> io::Result<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()?;
    let group = ProbeGroup(
        child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .map(Pid::from_raw),
    );
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("shell output unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("shell diagnostics unavailable"))?;
    let stderr_task = tokio::spawn(read_stderr(stderr));
    let result = tokio::time::timeout(timeout, async {
        let mut output = Vec::new();
        let mut buffer = [0; 4096];
        loop {
            let available = MAX_SHELL_OUTPUT.saturating_sub(output.len()) + 1;
            let read_len = available.min(buffer.len());
            let count = stdout.read(&mut buffer[..read_len]).await?;
            if count == 0 {
                return Ok(ReadOutcome::Exited(output, child.wait().await?));
            }
            output.extend_from_slice(&buffer[..count]);
            if output.len() > MAX_SHELL_OUTPUT {
                if has_sentinels(&output[..MAX_SHELL_OUTPUT]) {
                    output.truncate(MAX_SHELL_OUTPUT);
                    return Ok(ReadOutcome::Sentinel(output));
                }
                return Err(io::Error::other("shell output too large"));
            }
            if has_sentinels(&output) {
                return Ok(ReadOutcome::Sentinel(output));
            }
        }
    })
    .await;
    match result {
        Err(_) => {
            terminate(&mut child, group).await;
            let stderr = finish_stderr(stderr_task).await?;
            Err(with_stderr(
                io::Error::new(io::ErrorKind::TimedOut, "login shell timed out"),
                &stderr,
            ))
        }
        Ok(Err(error)) => {
            terminate(&mut child, group).await;
            let stderr = finish_stderr(stderr_task).await?;
            Err(with_stderr(error, &stderr))
        }
        Ok(Ok(ReadOutcome::Sentinel(output))) => {
            terminate(&mut child, group).await;
            let _ = finish_stderr(stderr_task).await?;
            Ok(output)
        }
        Ok(Ok(ReadOutcome::Exited(output, status))) => {
            terminate(&mut child, group).await;
            let stderr = finish_stderr(stderr_task).await?;
            if !status.success() {
                return Err(with_stderr(
                    io::Error::other(format!(
                        "login shell exited with status {}",
                        status.code().unwrap_or(255)
                    )),
                    &stderr,
                ));
            }
            if !has_sentinels(&output) {
                return Err(with_stderr(
                    io::Error::other("login shell output is missing PATH sentinels"),
                    &stderr,
                ));
            }
            Ok(output)
        }
    }
}

enum ReadOutcome {
    Sentinel(Vec<u8>),
    Exited(Vec<u8>, ExitStatus),
}

pub(super) fn has_sentinels(output: &[u8]) -> bool {
    let Some(start) = output
        .windows(START.len())
        .position(|window| window == START)
    else {
        return false;
    };
    output[start + START.len()..]
        .windows(END.len())
        .any(|window| window == END)
}

async fn read_stderr(mut stderr: impl tokio::io::AsyncRead + Unpin) -> io::Result<Vec<u8>> {
    let mut captured = Vec::with_capacity(MAX_SHELL_STDERR);
    let mut buffer = [0; 1024];
    loop {
        let count = stderr.read(&mut buffer).await?;
        if count == 0 {
            return Ok(captured);
        }
        let remaining = MAX_SHELL_STDERR.saturating_sub(captured.len());
        captured.extend_from_slice(&buffer[..count.min(remaining)]);
    }
}

async fn finish_stderr(
    mut task: tokio::task::JoinHandle<io::Result<Vec<u8>>>,
) -> io::Result<Vec<u8>> {
    match tokio::time::timeout(Duration::from_millis(100), &mut task).await {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => Err(io::Error::other(error)),
        Err(_) => {
            task.abort();
            Ok(Vec::new())
        }
    }
}

async fn terminate(child: &mut Child, group: ProbeGroup) {
    drop(group);
    let _ = child.kill().await;
    let _ = child.wait().await;
}

fn with_stderr(error: io::Error, stderr: &[u8]) -> io::Error {
    let stderr = sanitize_failure(&String::from_utf8_lossy(stderr));
    if stderr.is_empty() {
        error
    } else {
        io::Error::new(error.kind(), format!("{}; stderr: {stderr}", error))
    }
}

pub(super) fn sanitize_failure(reason: &str) -> String {
    let mut clean = String::with_capacity(reason.len());
    let mut chars = reason.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\x1b' {
            match chars.next() {
                Some('[') => {
                    for code in chars.by_ref() {
                        if ('@'..='~').contains(&code) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    while let Some(code) = chars.next() {
                        if code == '\x07' {
                            break;
                        }
                        if code == '\x1b' {
                            let _ = chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            }
        } else if character.is_control() {
            if character.is_whitespace() {
                clean.push(' ');
            }
        } else {
            clean.push(character);
        }
    }
    let mut words = Vec::new();
    let mut redact_next = false;
    for word in clean.split_whitespace() {
        if redact_next {
            words.push("<redacted>".to_owned());
            redact_next = false;
        } else if word.eq_ignore_ascii_case("authorization")
            || word.eq_ignore_ascii_case("authorization:")
        {
            words.push(format!("{word} <redacted>"));
            break;
        } else if [
            "password",
            "passwd",
            "passphrase",
            "token",
            "secret",
            "credential",
            "bearer",
        ]
        .iter()
        .any(|key| word.eq_ignore_ascii_case(key) || word.eq_ignore_ascii_case(&format!("{key}:")))
        {
            words.push(word.to_owned());
            redact_next = true;
        } else if let Some((key, value)) = word.split_once('=').or_else(|| word.split_once(':'))
            && [
                "password",
                "passwd",
                "passphrase",
                "token",
                "secret",
                "credential",
                "authorization",
                "bearer",
            ]
            .iter()
            .any(|known| key.to_ascii_lowercase().contains(known))
            && !value.is_empty()
        {
            words.push(format!("{key}=<redacted>"));
        } else {
            words.push(redact_url_password(word));
        }
    }
    let reason = words.join(" ");
    let mut chars = reason.chars();
    let prefix: String = chars.by_ref().take(240).collect();
    if chars.next().is_some() {
        prefix
    } else {
        reason
    }
}

fn redact_url_password(token: &str) -> String {
    let Some(scheme) = token.find("://") else {
        return token.to_owned();
    };
    let user_start = scheme + 3;
    let Some(user_end) = token[user_start..]
        .find('@')
        .map(|offset| user_start + offset)
    else {
        return token.to_owned();
    };
    let Some(password_start) = token[user_start..user_end]
        .find(':')
        .map(|offset| user_start + offset + 1)
    else {
        return token.to_owned();
    };
    format!(
        "{}<redacted>{}",
        &token[..password_start],
        &token[user_end..]
    )
}
