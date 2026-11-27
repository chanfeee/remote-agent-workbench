use crate::{
    ClientError,
    connection::SshEndpoint,
    ssh::{SshTransport, quote},
};
use remote_codex_protocol::ServiceStart;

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

/// A busy supervisor remains usable if the subsequent handshake validates its
/// identity and protocol. Its update waits until the service is idle.
pub(crate) async fn ensure(
    ssh: &SshTransport,
    endpoint: &SshEndpoint,
    program: &str,
    root: &str,
) -> Result<bool, Error> {
    let script = format!(
        "exec {} --state {} ensure --json\n",
        quote(program)?,
        quote(root)?
    );
    let output = ssh.capture_script(endpoint, &script).await?;
    match decode(output.status, &output.stdout, &output.stderr)? {
        ServiceStart::Ready => Ok(false),
        ServiceStart::Waiting(activity) if activity.channels >= 0 && activity.jobs >= 0 => Ok(true),
        ServiceStart::Failed(mut fault) => {
            if fault.code == "SERVICE_ERROR" && fault.message == "remote service failed to start" {
                fault
                    .message
                    .push_str(&format!(". See {root}/service.log on the SSH host"));
            }
            Err(ClientError::from(fault).into())
        }
        _ => Err(ClientError::RemoteResponse.into()),
    }
}

fn decode(status: i32, stdout: &[u8], stderr: &[u8]) -> Result<ServiceStart, Error> {
    if status == 255 {
        return Err(ClientError::Ssh(255).into());
    }
    let result = serde_json::from_slice::<ServiceStart>(stdout).map_err(|_| {
        let diagnostic: String = String::from_utf8_lossy(stderr)
            .chars()
            .filter(|c| !c.is_control() || *c == '\n')
            .take(1024)
            .collect();
        let error = ClientError::RemoteFault(
            "SERVICE_START_FAILED".into(),
            if diagnostic.trim().is_empty() {
                "remote service did not return a valid startup result".into()
            } else {
                diagnostic.trim().into()
            },
            false,
        );
        if status == 127 {
            Error::MissingExecutable(error)
        } else {
            Error::Other(error)
        }
    })?;
    if status != 0 && !matches!(result, ServiceStart::Failed(_)) {
        return Err(ClientError::RemoteResponse.into());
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
    fn valid_service_results_are_not_missing_executables() {
        let ready = br#"{"status":"ready"}"#;
        assert!(matches!(decode(0, ready, b""), Ok(ServiceStart::Ready)));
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
}
