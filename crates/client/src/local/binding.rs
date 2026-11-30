use super::*;

pub(super) fn validate(binding: &SessionBinding, remote: &Remote, home: &Path) -> Result<()> {
    if binding.server_id != remote.server.id || binding.remote_identity != remote.identity.identity
    {
        return Err(ClientError::Argument(
            "session belongs to another execution environment",
        ));
    }
    if Path::new(&binding.codex_home) != home {
        return Err(ClientError::Argument(
            "session belongs to a different local CODEX_HOME",
        ));
    }
    if !matches!(
        binding.execution_mode.as_str(),
        "sandboxed" | "unrestricted"
    ) {
        return Err(ClientError::Argument(
            "invalid saved session execution mode",
        ));
    }
    Ok(())
}
