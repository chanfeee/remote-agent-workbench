pub(super) fn failure_message(status: i32, detail: &str) -> String {
    let summary = summarize(status, detail);
    truncate(&format!("SSH connection failed: {summary}"), 240)
}

fn summarize(status: i32, detail: &str) -> String {
    let detail = strip_terminal_controls(detail);
    let lower = detail.to_ascii_lowercase();
    let summary = if lower.contains("expired")
        && ["kerberos", "gssapi", "ticket", "credential cache", "credentials cache"]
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
        detail
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(redact_credentials)
            .filter(|line| !line.is_empty())
            .unwrap_or_else(|| format!("SSH exited with status {status}"))
    };
    truncate(&summary, 240)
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
        } else if character.is_control() {
            if character.is_whitespace() {
                clean.push(' ');
            }
        } else {
            clean.push(character);
        }
    }
    clean.split_whitespace().collect::<Vec<_>>().join(" ")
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
        if ["bearer", "password", "passwd", "passphrase", "token", "secret", "credential"]
            .iter()
            .any(|key| lower == *key || lower == format!("{key}:"))
        {
            redacted.push(token.to_owned());
            redact_next = true;
            continue;
        }
        let assignment = token.split_once('=').or_else(|| token.split_once(':'));
        if let Some((key, value)) = assignment
            && ["password", "passwd", "passphrase", "token", "secret", "credential", "authorization", "bearer"]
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
    let Some(user_end) = token[user_start..].find('@').map(|offset| user_start + offset) else {
        return token.to_owned();
    };
    let Some(password_start) = token[user_start..user_end]
        .find(':')
        .map(|offset| user_start + offset + 1)
    else {
        return token.to_owned();
    };
    format!("{}<redacted>{}", &token[..password_start], &token[user_end..])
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
