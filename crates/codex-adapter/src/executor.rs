//! Native exec-server transport. No model, account, or conversation API is used.
use remote_codex_core::config::{BASE_PROCESS_ENVIRONMENT, is_blocked_executor_environment};
use remote_codex_protocol::{Fault, codec};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path, process::Stdio, sync::Arc};
use tokio::{
    io::BufReader,
    process::{Child, ChildStdin},
    sync::{Mutex, mpsc},
};

fn configure_environment(
    command: &mut tokio::process::Command,
    home: &Path,
    env: &BTreeMap<String, String>,
) {
    command.env_clear();
    for name in BASE_PROCESS_ENVIRONMENT {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
        .env("TOKIO_WORKER_THREADS", "4")
        .envs(
            env.iter()
                .filter(|(name, _)| !is_blocked_executor_environment(name)),
        )
        .env("CODEX_HOME", home);
}

pub struct Executor {
    child: Child,
    input: ExecutorInput,
    output: mpsc::Receiver<Result<Value, Fault>>,
    reader: tokio::task::JoinHandle<()>,
}

/// Serializes messages to the same native executor, including control requests.
#[derive(Clone)]
pub struct ExecutorInput(Arc<Mutex<ChildStdin>>);

impl ExecutorInput {
    pub async fn send(&self, value: &Value) -> Result<(), Fault> {
        codec::write(&mut *self.0.lock().await, value)
            .await
            .map_err(|_| Fault::unknown("native execution transport closed"))
    }
}

impl Executor {
    pub async fn start(
        program: &Path,
        home: &Path,
        env: &BTreeMap<String, String>,
    ) -> Result<Self, Fault> {
        let mut command = tokio::process::Command::new(program);
        configure_environment(&mut command, home, env);
        command
            .args(["exec-server", "--listen", "stdio"])
            .current_dir(home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|_| {
            Fault::new(
                "EXECUTOR_START_FAILED",
                "cannot start native execution backend",
            )
        })?;
        let input = child
            .stdin
            .take()
            .ok_or_else(|| Fault::new("EXECUTOR_START_FAILED", "executor input unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Fault::new("EXECUTOR_START_FAILED", "executor output unavailable"))?;
        let (send, output) = mpsc::channel(64);
        let reader = tokio::spawn(async move {
            let mut input = codec::Reader::new(BufReader::new(stdout));
            loop {
                match input.next::<Value>().await {
                    Ok(Some(value)) => {
                        if send.send(Ok(value)).await.is_err() {
                            break;
                        }
                    }
                    _ => {
                        let _ = send
                            .send(Err(Fault::unknown("native executor stopped")))
                            .await;
                        break;
                    }
                }
            }
        });
        Ok(Self {
            child,
            input: ExecutorInput(Arc::new(Mutex::new(input))),
            output,
            reader,
        })
    }
    pub fn input(&self) -> ExecutorInput {
        self.input.clone()
    }
    pub async fn send(&mut self, value: &Value) -> Result<(), Fault> {
        self.input.send(value).await
    }
    pub async fn next(&mut self) -> Option<Result<Value, Fault>> {
        self.output.recv().await
    }
    pub async fn shutdown(&mut self) {
        self.reader.abort();
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
    }
}

impl Drop for Executor {
    fn drop(&mut self) {
        self.reader.abort();
        if let Some(id) = self.child.id().and_then(|p| i32::try_from(p).ok()) {
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(id),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn executor_keeps_cluster_and_base_environment_and_strips_supplied_credentials() {
        let mut command = tokio::process::Command::new("codex");
        let blocked = [
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "CODEX_ACCESS_TOKEN",
            "CODEX_AUTH_JSON",
            "REMOTE_CODEX_FOO",
            "remote_codex_bar",
            "codex_home",
        ];
        let allowed = [
            ("PATH", "/opt/condor/bin"),
            ("KRB5CCNAME", "FILE:/tmp/krb5cc"),
            ("CONDOR_SCHEDD", "schedd.example"),
            ("X509_USER_PROXY", "/tmp/x509up"),
        ];
        let env = blocked
            .iter()
            .map(|&name| (name, "secret"))
            .chain(allowed)
            .chain([("CODEX_HOME", "/untrusted")])
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        let home = Path::new("/private/executor");
        configure_environment(&mut command, home, &env);
        let child_env: BTreeMap<_, _> = command.as_std().get_envs().collect();
        for name in blocked {
            assert!(!child_env.contains_key(OsStr::new(name)), "{name}");
        }
        for (name, value) in allowed {
            assert_eq!(
                child_env.get(OsStr::new(name)),
                Some(&Some(OsStr::new(value)))
            );
        }
        for name in BASE_PROCESS_ENVIRONMENT
            .into_iter()
            .filter(|name| *name != "PATH")
        {
            assert_eq!(
                child_env.get(OsStr::new(name)).copied().flatten(),
                std::env::var_os(name).as_deref(),
            );
        }
        assert_eq!(
            child_env.get(OsStr::new("CODEX_HOME")),
            Some(&Some(home.as_os_str()))
        );
    }
}
