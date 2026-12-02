use crate::ClientError;
use remote_codex_protocol::Fault;

fn failure_message(status: i32, detail: &str) -> String {
    let summary = summarize(status, detail);
    truncate(&format!("SSH connection failed: {summary}"), 240)
}

pub(super) fn connection_error(status: i32, detail: &str) -> ClientError {
    ssh_access_error(detail).unwrap_or_else(|| {
        ClientError::RemoteFault("SSH_FAILED".into(), failure_message(status, detail), true)
    })
}

pub(crate) fn ssh_access_error(detail: &str) -> Option<ClientError> {
    let clean = strip_terminal_controls(detail);
    if clean.contains("REMOTE HOST IDENTIFICATION HAS CHANGED")
        || clean.contains("Host key verification failed")
    {
        return Some(Fault::new(
            "SSH_IDENTITY_REQUIRED",
            "SSH host identity could not be verified. Verify the host key in local OpenSSH before retrying.",
        ).into());
    }
    let lower = clean.to_ascii_lowercase();
    let failure = auth_failure_detail(&clean);
    let kerberos_only = lower.lines().any(|line| {
        line.split_once("permission denied (")
            .and_then(|(_, methods)| methods.split_once(')'))
            .is_some_and(|(methods, _)| {
                methods
                    .split(',')
                    .all(|method| matches!(method.trim(), "gssapi-with-mic" | "gssapi-keyex"))
            })
    });
    let kerberos_credentials = [
        "kerberos",
        "gssapi",
        "credentials cache",
        "credential cache",
        "credential ticket",
    ]
    .iter()
    .any(|term| lower.contains(term))
        && [
            "expired",
            "no credential",
            "no kerberos",
            "not found",
            "unavailable",
        ]
        .iter()
        .any(|term| lower.contains(term));
    // A local hook can print a kinit error before SSH attempts authentication.
    if kerberos_only || (kerberos_credentials && (failure.is_some() || lower.contains("gssapi"))) {
        let problem = if lower.contains("expired") {
            "Kerberos credentials expired."
        } else {
            "Kerberos credentials could not authenticate this connection."
        };
        return Some(Fault::new(
            "SSH_AUTH_REQUIRED",
            &format!("SSH/Kerberos authentication failed. {problem} Renew your ticket with kinit or your Windows sign-in and retry."),
        ).into());
    }
    failure.map(|detail| {
        Fault::new(
            "SSH_AUTH_REQUIRED",
            &format!("SSH authentication is required to restore this connection ({detail})"),
        )
        .into()
    })
}

pub(super) fn operation_error(status: i32, stderr: &[u8]) -> crate::ClientError {
    let detail = String::from_utf8_lossy(stderr);
    if status == 255 {
        return ssh_access_error(&detail).unwrap_or(ClientError::Ssh(status));
    }
    let detail = strip_terminal_controls(&detail);
    if status == 75 || detail.trim().is_empty() {
        return crate::ClientError::Ssh(status);
    }
    crate::ClientError::SshOperation(status, truncate(&summarize_lines(status, &detail), 180))
}

pub(crate) fn startup_stderr_summary(bytes: &[u8]) -> String {
    // Startup shells can print arbitrary environment values. Only report the
    // classes of known diagnostics, using fixed text and counts.
    let clean = strip_terminal_controls(&String::from_utf8_lossy(bytes));
    let terminal_warnings = clean
        .lines()
        .filter(|line| line.starts_with("tput:"))
        .count();
    let detail = clean.to_ascii_lowercase();
    let mut summary = String::new();
    if terminal_warnings > 0 {
        summary.push_str(&format!(
            "\nTerminal configuration warnings: {terminal_warnings} lines."
        ));
    }
    for warning in [
        "tput: No value for $TERM and no -T specified",
        "tput: No terminal type specified and no TERM environment variable.",
        "tput: no terminal",
    ] {
        if clean.lines().any(|line| line.trim() == warning) {
            summary.push('\n');
            summary.push_str(warning);
        }
    }
    for (markers, explanation) in [
        (&["permission denied"][..], "Permission denied."),
        (
            &["not found", "no such file or directory"],
            "A command or file was not found.",
        ),
        (
            &["error while loading shared libraries", "library not loaded"],
            "A shared library failed to load.",
        ),
        (
            &["exec format error", "cannot execute binary file"],
            "The executable format was rejected.",
        ),
    ] {
        if markers.iter().any(|marker| detail.contains(marker)) {
            summary.push('\n');
            summary.push_str(explanation);
        }
    }
    summary
}

pub(crate) fn startup_fault_message(message: &str) -> String {
    let clean = strip_terminal_controls(message);
    let mut private_key = false;
    clean
        .lines()
        .filter_map(|line| {
            let lower = line.to_ascii_lowercase();
            if lower.contains("-----begin ") && lower.contains("private key-----") {
                private_key = true;
                return Some("<redacted>");
            }
            if private_key {
                private_key = !(lower.contains("-----end ") && lower.contains("private key-----"));
                return None;
            }
            let api_key = lower.split([' ', '\t', '=', ':', '"', '\'']).any(|part| {
                !part.contains('/')
                    && (matches!(part, "api_key" | "api-key" | "--api-key")
                        || part.ends_with("_api_key"))
            });
            if api_key || redact_credentials(line).contains("<redacted>") {
                // A quoted secret can span multiple tokens. Keep the other
                // structured lines, including the attempt log location.
                return Some("<redacted>");
            }
            Some(line)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn auth_failure_detail(detail: &str) -> Option<String> {
    let mut failures = Vec::new();
    for line in detail.lines() {
        let lower = line.to_ascii_lowercase();
        if [
            "permission denied",
            "too many authentication failures",
            "authentication failed",
            "authentication failure",
            "no supported authentication methods",
        ]
        .iter()
        .any(|term| lower.contains(term))
        {
            let line = redact_credentials(line);
            if !failures.contains(&line) {
                failures.push(line);
            }
        }
    }
    (!failures.is_empty()).then(|| truncate(&failures.join(" "), 180))
}

fn summarize(status: i32, detail: &str) -> String {
    let detail = strip_terminal_controls(detail);
    let lower = detail
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    if lower.contains("expired")
        && [
            "kerberos",
            "gssapi",
            "ticket",
            "credential cache",
            "credentials cache",
        ]
        .iter()
        .any(|term| lower.contains(term))
    {
        "Kerberos credentials expired".to_owned()
    } else if [
        "could not resolve hostname",
        "name or service not known",
        "temporary failure in name resolution",
        "no such host",
    ]
    .iter()
    .any(|term| lower.contains(term))
    {
        "SSH hostname resolution failed".to_owned()
    } else if lower.contains("proxyjump") || lower.contains("proxycommand") {
        "SSH ProxyJump connection failed".to_owned()
    } else if lower.contains("connection refused") {
        "SSH connection refused".to_owned()
    } else if lower.contains("operation timed out") || lower.contains("connection timed out") {
        "SSH connection timed out".to_owned()
    } else if lower.contains("no route to host") {
        "SSH network route unavailable".to_owned()
    } else if lower.contains("connection reset") {
        "SSH connection reset".to_owned()
    } else {
        summarize_lines(status, &detail)
    }
}

fn summarize_lines(status: i32, detail: &str) -> String {
    let mut lines = Vec::new();
    let mut errors = Vec::new();
    for line in detail
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("warning: permanently added") || lower.starts_with("authenticated to ")
        {
            continue;
        }
        if !lines.contains(&line) {
            lines.push(line);
            if lower.starts_with("ssh:")
                || lower.starts_with("kex_exchange_identification:")
                || ["error", "failed", "fatal", "denied"]
                    .iter()
                    .any(|term| lower.contains(term))
            {
                errors.push(line);
            }
        }
    }
    if lines.is_empty() {
        return format!("SSH exited with status {status}");
    }
    let selected = if errors.is_empty() { lines } else { errors };
    redact_credentials(&selected.join(" "))
}

fn strip_terminal_controls(detail: &str) -> String {
    let mut chars = detail.chars().peekable();
    let mut clean = String::with_capacity(detail.len());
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
        } else if matches!(character, '\n' | '\r') {
            clean.push('\n');
        } else if character.is_control() {
            if character.is_whitespace() {
                clean.push(' ');
            }
        } else {
            clean.push(character);
        }
    }
    clean
}

fn redact_credentials(line: &str) -> String {
    let mut redacted = Vec::new();
    let mut redact_next = false;
    for token in line.split_whitespace() {
        if redact_next {
            if token == "=" || token == ":" {
                redacted.push(token.to_owned());
                continue;
            }
            redacted.push("<redacted>".to_owned());
            redact_next = false;
            continue;
        }
        let lower = token.to_ascii_lowercase();
        if lower == "authorization:" || lower == "authorization" {
            redacted.push(format!("{token} <redacted>"));
            break;
        }
        if [
            "bearer",
            "password",
            "passwd",
            "passphrase",
            "token",
            "secret",
            "credential",
        ]
        .iter()
        .any(|key| lower == *key || lower == format!("{key}:"))
        {
            redacted.push(token.to_owned());
            redact_next = true;
            continue;
        }
        let assignment = token.split_once('=').or_else(|| token.split_once(':'));
        if let Some((key, value)) = assignment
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
            redacted.push(format!("{key}=<redacted>"));
        } else {
            redacted.push(redact_url_password(token));
        }
    }
    redacted.join(" ")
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

fn truncate(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        prefix
    } else {
        value.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_error_preserves_a_sanitized_diagnostic_and_error_class() {
        let error = operation_error(
            1,
            b"\x1b[31mstat: Permission denied token=fixture-secret\x1b[0m",
        );
        assert_eq!(
            error.to_string(),
            "SSH operation failed (exit 1): stat: Permission denied token=<redacted>. The saved connection is available for retry"
        );
        assert_eq!(error.code(), "REMOTE_OPERATION_FAILED");
        assert!(error.outcome_is_unknown());
        assert!(!error.retryable());
        assert_eq!(error.exit_code(), 7);
        assert!(matches!(
            operation_error(1, b"\n"),
            crate::ClientError::Ssh(1)
        ));
        for status in [75, 255] {
            let error = operation_error(status, b"fixture diagnostic");
            assert!(matches!(error, crate::ClientError::Ssh(code) if code == status));
            assert!(error.retryable());
        }
    }

    #[test]
    fn error_after_long_banner_and_benign_messages_is_preserved_and_redacted() {
        let banner = "Welcome to the fixture. ".repeat(20);
        let detail = format!(
            "{banner}\r\nWarning: Permanently added fixture.invalid\r\nAuthenticated to fixture.invalid\n\x1b[31mssh: banner exchange: invalid format token=fixture-secret\x1b[0m"
        );
        assert_eq!(
            failure_message(255, &detail),
            "SSH connection failed: ssh: banner exchange: invalid format token=<redacted>"
        );
    }

    #[test]
    fn unclassified_stderr_joins_distinct_lines_within_the_message_limit() {
        let detail = "\npeer closed\npeer closed\r\nexit without a status\n";
        assert_eq!(
            failure_message(255, detail),
            "SSH connection failed: peer closed exit without a status"
        );
        let detail = format!("{detail}{}", "é".repeat(250));
        assert_eq!(failure_message(255, &detail).chars().count(), 240);
    }
}
