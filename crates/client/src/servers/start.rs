use crate::{
    ClientError,
    connection::SshEndpoint,
    ssh::{SshTransport, quote, ssh_access_error, startup_fault_message, startup_stderr_summary},
};
use remote_codex_protocol::{ServiceActivity, ServiceStart};

#[derive(Debug)]
pub(crate) enum Error {
    MissingExecutable(ClientError),
    Other(ClientError),
}

impl From<ClientError> for Error {
    fn from(error: ClientError) -> Self {
        Self::Other(error)
    }
}

impl From<Error> for ClientError {
    fn from(error: Error) -> Self {
        match error {
            Error::MissingExecutable(error) | Error::Other(error) => error,
        }
    }
}

pub(crate) fn matches_bundle(program: Option<&str>, sha256: &str) -> bool {
    program.is_some_and(|path| path.ends_with(&format!("/{sha256}/remote-codex-server")))
}

/// A busy supervisor remains usable if the subsequent handshake validates its
/// identity and protocol. Its update waits until the service is idle.
pub(crate) async fn ensure(
    ssh: &SshTransport,
    endpoint: &SshEndpoint,
    program: &str,
    root: &str,
) -> Result<Option<ServiceActivity>, Error> {
    let script = format!(
        "exec {} --state {} ensure --json\n",
        quote(program)?,
        quote(root)?
    );
    let output = ssh.capture_script(endpoint, &script).await?;
    match decode(output.status, &output.stdout, &output.stderr)? {
        ServiceStart::Ready => Ok(None),
        ServiceStart::Waiting(activity)
            if activity.channels >= 0 && activity.jobs >= 0 && activity.transfers >= 0 =>
        {
            Ok(Some(activity))
        }
        ServiceStart::Failed(mut fault) => {
            if fault.code == "SERVICE_ERROR" && fault.message == "remote service failed to start" {
                fault.message = format!(
                    "Remote service startup failed. See {:?} on the SSH host.",
                    format!("{root}/service.log")
                );
            } else {
                fault.message = format!("Remote service startup failed.\n{}", fault.message);
            }
            fault.message.push('\n');
            fault
                .message
                .push_str(&startup_diagnostic(output.status, &output.stderr));
            Err(ClientError::from(fault).into())
        }
        _ => Err(ClientError::RemoteResponse.into()),
    }
}

fn startup_diagnostic(status: i32, stderr: &[u8]) -> String {
    let mut message = format!("ensure --json exited with status {status}.");
    if !stderr.is_empty() {
        message.push_str(&format!("\nstderr: {} bytes.", stderr.len()));
        message.push_str(&startup_stderr_summary(stderr));
    }
    message
}

fn decode(status: i32, stdout: &[u8], stderr: &[u8]) -> Result<ServiceStart, Error> {
    if status == 255 {
        let detail = String::from_utf8_lossy(stderr);
        return Err(ssh_access_error(&detail)
            .unwrap_or(ClientError::Ssh(status))
            .into());
    }
    let mut result = serde_json::from_slice::<ServiceStart>(stdout).map_err(|parse| {
        let mut diagnostic = String::from("Remote service startup failed.\n");
        diagnostic.push_str(&startup_diagnostic(status, stderr));
        diagnostic.push_str(&format!(
            "\nInvalid startup response ({} stdout bytes, line {}, column {}).",
            stdout.len(),
            parse.line(),
            parse.column()
        ));
        let error = ClientError::RemoteFault("SERVICE_START_FAILED".into(), diagnostic, false);
        if status == 127 {
            Error::MissingExecutable(error)
        } else {
            Error::Other(error)
        }
    })?;
    if status != 0 && !matches!(result, ServiceStart::Failed(_)) {
        return Err(ClientError::RemoteResponse.into());
    }
    if let ServiceStart::Failed(fault) = &mut result {
        fault.message = startup_fault_message(&fault.message);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_executable_is_a_recoverable_startup_failure() {
        let stderr = b"sh: 1: exec: /tmp/remote-codex-server: not found";
        let result = decode(127, b"", stderr);
        assert!(matches!(result, Err(Error::MissingExecutable(_))));
        assert_eq!(
            result
                .err()
                .map(ClientError::from)
                .as_ref()
                .map(ClientError::code),
            Some("SERVICE_START_FAILED")
        );
        assert!(matches!(
            decode(126, b"", b"Permission denied"),
            Err(Error::Other(ClientError::RemoteFault(..)))
        ));
        assert!(matches!(
            decode(255, b"", b"Connection lost"),
            Err(Error::Other(ClientError::Ssh(255)))
        ));
    }

    #[test]
    fn ssh_kerberos_failure_during_startup_is_an_authentication_fault() {
        let result = decode(255, b"", b"fixture: Permission denied (gssapi-with-mic).");
        let fault = result
            .err()
            .map(|error| ClientError::from(error).into_fault());
        assert!(fault.is_some_and(|fault| {
            fault.code == "SSH_AUTH_REQUIRED"
                && fault
                    .message
                    .starts_with("SSH/Kerberos authentication failed.")
                && fault.message.contains("kinit")
        }));
    }

    #[test]
    fn valid_service_results_are_not_missing_executables() {
        let ready = br#"{"status":"ready"}"#;
        assert!(matches!(
            decode(0, ready, b"tput: no terminal"),
            Ok(ServiceStart::Ready)
        ));
        assert!(matches!(
            decode(127, ready, b""),
            Err(Error::Other(ClientError::RemoteResponse))
        ));
        let failed = br#"{"status":"failed","details":{"code":"SERVICE_ERROR","message":"remote service failed to start","outcome_unknown":false}}"#;
        assert!(matches!(
            decode(127, failed, b""),
            Ok(ServiceStart::Failed(fault)) if fault.code == "SERVICE_ERROR"
        ));
    }

    #[test]
    fn startup_response_errors_distinguish_shell_noise_from_the_final_diagnostic()
    -> std::result::Result<(), &'static str> {
        let stderr = format!(
            "{}\nloader failed: permission denied\nfixture-unlabeled-secret",
            "tput: no terminal\n".repeat(80)
        );
        let stdout = br#"{"status":"fixture-unknown-variant-secret"}"#;
        let Err(Error::MissingExecutable(ClientError::RemoteFault(_, message, _))) =
            decode(127, stdout, stderr.as_bytes())
        else {
            return Err("expected missing executable");
        };
        assert!(message.contains("status 127"));
        assert!(message.contains("Terminal configuration warnings: 80 lines."));
        assert!(message.contains("tput: no terminal"));
        assert!(message.contains("Permission denied."));
        assert!(message.contains(&format!("{} stdout bytes", stdout.len())));
        assert!(!message.contains("fixture-"));
        Ok(())
    }

    #[test]
    fn structured_startup_fault_keeps_status_and_log_location_after_redaction() {
        let failure = remote_codex_protocol::Fault::new(
            "SERVICE_ERROR",
            "OPENAI_API_KEY=fixture-key\npassword=\"fixture two words\"\n-----BEGIN PRIVATE KEY-----\nfixture-pem\n-----END PRIVATE KEY-----\nserve: exit status: 7.\nStartup log on the SSH host: \"/fixture/api-key-research/log\".",
        );
        let response = serde_json::json!(ServiceStart::Failed(failure)).to_string();
        let result = decode(7, response.as_bytes(), b"");
        assert!(matches!(result, Ok(ServiceStart::Failed(fault))
            if fault.message == "<redacted>\n<redacted>\n<redacted>\nserve: exit status: 7.\nStartup log on the SSH host: \"/fixture/api-key-research/log\"."));
    }
}
