use crate::{
    ClientError, Result,
    connection::SshEndpoint,
    progress::{PrepareEvent, PrepareStage},
    ssh::{SshTransport, quote},
};
use remote_codex_protocol::Fault;

pub(crate) async fn verify_installed(
    ssh: &SshTransport,
    endpoint: &SshEndpoint,
    path: &str,
    version: &str,
    progress: impl Fn(PrepareEvent),
) -> Result<()> {
    progress(PrepareEvent::Stage(PrepareStage::InspectRuntime));
    let output = ssh.capture_script(endpoint, &version_script(path)?).await?;
    if output.status == 255 {
        return Err(ClientError::Ssh(255));
    }
    if output.status != 0 {
        return Err(Fault::new(
            "RUNTIME_UNAVAILABLE",
            &format!(
                "could not run the remote Codex version check (exit {}); check execution.codex_path and the executable's interpreter and permissions",
                output.status
            ),
        )
        .into());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    if stdout.lines().last().map(str::trim) != Some(format!("codex-cli {version}").as_str()) {
        return Err(Fault::new(
            "RUNTIME_VERSION_MISMATCH",
            &format!(
                "remote Codex configured by execution.codex_path must report codex-cli {version}"
            ),
        )
        .into());
    }
    progress(PrepareEvent::Stage(PrepareStage::Prepared));
    Ok(())
}

fn version_script(path: &str) -> Result<String> {
    let program = quote(path)?;
    let mut script = format!("test -f {program} && test -x {program} || exit 126\n");
    // npm wrappers locate Node through PATH, even when invoked by absolute path.
    if let Some(directory) = remote_codex_core::path::executable_directory(path) {
        let directory = quote(directory)?;
        script.push_str(&format!("export PATH={directory}${{PATH:+:\"$PATH\"}}\n"));
    }
    script.push_str(&format!("exec {program} --version\n"));
    Ok(script)
}

#[cfg(all(test, unix))]
mod tests {
    use super::version_script;
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};

    #[test]
    fn version_probe_resolves_a_sibling_interpreter_without_a_login_path()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let bin = root.path().join("tool's bin");
        fs::create_dir(&bin)?;
        let program = bin.join("codex");
        let interpreter = bin.join("rc-test-codex-interpreter");
        fs::write(&program, "#!/usr/bin/env rc-test-codex-interpreter\n")?;
        fs::write(
            &interpreter,
            "#!/bin/sh\ntest \"$2\" = --version && printf 'codex-cli 1.2.3\\n'\n",
        )?;
        for path in [&program, &interpreter] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }

        let output = Command::new("/bin/sh")
            .arg("-c")
            .arg(version_script(
                program.to_str().ok_or("invalid test path")?,
            )?)
            .env("PATH", "/usr/bin:/bin")
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, b"codex-cli 1.2.3\n");
        Ok(())
    }
}
