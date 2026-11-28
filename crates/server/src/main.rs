use clap::{Parser, Subcommand};
use nix::{
    errno::Errno,
    fcntl::{Flock, FlockArg},
};
use remote_codex_protocol::Fault;
use remote_codex_server::{Result, installation, paths, service::Service};
use std::{
    fs::File,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    net::{UnixListener, UnixStream},
    process::Command,
};

#[derive(Parser)]
#[command(version)]
struct Args {
    #[arg(long)]
    state: Option<PathBuf>,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    Serve,
    Ensure {
        #[arg(long)]
        json: bool,
    },
    Relay,
}

// Each SSH relay and startup check is a separate process. Sizing each runtime
// to the host's CPU count can exhaust per-user thread limits on login nodes.
#[tokio::main(worker_threads = 2)]
async fn main() -> std::process::ExitCode {
    let args = Args::parse();
    let json = matches!(args.command, Action::Ensure { json: true });
    match run(args).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            if json {
                print_status(&remote_codex_protocol::ServiceStart::Failed(error));
            } else {
                eprintln!("remote-codex-server: {} [{}]", error.message, error.code);
            }
            std::process::ExitCode::from(7)
        }
    }
}

async fn run(args: Args) -> Result<()> {
    let root = match args.state {
        Some(path) => path,
        None => PathBuf::from(
            std::env::var_os("HOME").ok_or_else(|| fault("SSH user home is unavailable"))?,
        )
        .join(".local/share/remote-codex"),
    };
    paths::private(&root)?;
    let socket = paths::socket(&root)?;
    match args.command {
        Action::Serve => {
            let _lock = service_lock(&socket)?;
            if socket.exists() {
                std::fs::remove_file(&socket)
                    .map_err(|_| fault("cannot replace stale service socket"))?;
            }
            let service = Service::open(&root).await?;
            let listener = UnixListener::bind(&socket)
                .map_err(|_| fault("cannot bind private service socket"))?;
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))
                .map_err(|_| fault("cannot protect service socket"))?;
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .map_err(|_| fault("cannot watch shutdown signal"))?;
            let result = tokio::select! {
                result=service.clone().serve(listener)=>result,
                _=term.recv()=>Ok(()),
                _=tokio::signal::ctrl_c()=>Ok(()),
                _=service.shutdown_notified()=>Ok(()),
            };
            service.begin_shutdown();
            service.shutdown().await;
            let _ = std::fs::remove_file(&socket);
            result
        }
        Action::Ensure { json } => {
            use remote_codex_protocol::ServiceStart;
            use remote_codex_server::installation::Preparation;
            let build = installation::build_id()?;
            let mut preparation = installation::prepare(&root, &socket, &build).await?;
            if matches!(preparation, Preparation::Start(None))
                && let Some(legacy_xdg) = paths::xdg_runtime_socket(&root)
            {
                preparation = installation::prepare(&root, &legacy_xdg, &build).await?;
            }
            let identity = match preparation {
                Preparation::Ready => {
                    if json {
                        print_status(&ServiceStart::Ready);
                    }
                    return Ok(());
                }
                Preparation::Waiting(activity) => {
                    if json {
                        print_status(&ServiceStart::Waiting(activity));
                        return Ok(());
                    }
                    return Err(activity.fault());
                }
                Preparation::Start(identity) => identity,
            };
            let log = paths::file(&root.join("service.log"))?;
            let executable =
                std::env::current_exe().map_err(|_| fault("cannot locate service executable"))?;
            let mut child = Command::new(executable)
                .arg("--state")
                .arg(&root)
                .arg("serve")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(log)
                .process_group(0)
                .spawn()
                .map_err(|_| fault("cannot launch remote service"))?;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
            loop {
                if installation::ready(&socket, identity.as_deref(), &build).await? {
                    if json {
                        print_status(&ServiceStart::Ready);
                    }
                    return Ok(());
                }
                if child
                    .try_wait()
                    .map_err(|_| fault("cannot inspect service process"))?
                    .is_some()
                {
                    return Err(fault("remote service failed to start"));
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(fault("remote service startup timed out"));
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        Action::Relay => {
            let stream = relay_stream(&socket, || paths::xdg_runtime_socket(&root)).await?;
            let (mut read, mut write) = stream.into_split();
            let mut stdin = tokio::io::stdin();
            let mut stdout = tokio::io::stdout();
            let sender = async {
                use tokio::io::AsyncWriteExt;
                tokio::io::copy(&mut stdin, &mut write).await?;
                write.shutdown().await
            };
            let receiver = tokio::io::copy(&mut read, &mut stdout);
            tokio::pin!(sender, receiver);
            tokio::select! {
                sent = &mut sender => { sent.map_err(|_| fault("relay input closed"))?; receiver.await.map_err(|_| fault("relay output closed"))?; }
                received = &mut receiver => { received.map_err(|_| fault("relay output closed"))?; }
            }
            Ok(())
        }
    }
}

async fn relay_stream(
    socket: &Path,
    legacy_socket: impl FnOnce() -> Option<PathBuf>,
) -> Result<UnixStream> {
    let mut connection = UnixStream::connect(socket).await;
    if connection.as_ref().is_err_and(|error| {
        matches!(
            error.kind(),
            ErrorKind::NotFound | ErrorKind::ConnectionRefused
        )
    }) && let Some(legacy) = legacy_socket()
    {
        connection = UnixStream::connect(legacy).await;
    }
    connection.map_err(|_| fault("remote service is not running"))
}

fn service_lock(socket: &Path) -> Result<Flock<File>> {
    let file = paths::file(&paths::host_lock(socket))?;
    Flock::lock(file, FlockArg::LockExclusiveNonblock).map_err(|(_, error)| match error {
        Errno::EAGAIN => fault("another remote service owns this installation"),
        _ => fault(&format!(
            "cannot lock remote service installation ({error})"
        )),
    })
}

fn fault(message: &str) -> Fault {
    Fault::new("SERVICE_ERROR", message)
}

fn print_status(status: &remote_codex_protocol::ServiceStart) {
    println!("{}", serde_json::json!(status));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn relay_connects_to_legacy_socket_when_primary_is_stale()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let runtime = tempfile::tempdir_in("/tmp")?;
        let primary = runtime.path().join("primary.sock");
        let legacy = runtime.path().join("legacy.sock");
        drop(UnixListener::bind(&primary)?);
        let listener = UnixListener::bind(&legacy)?;
        let stream = relay_stream(&primary, || Some(legacy.clone())).await?;
        assert_eq!(stream.peer_addr()?.as_pathname(), Some(legacy.as_path()));
        drop(listener);
        Ok(())
    }

    #[test]
    fn host_locks_are_independent_of_the_shared_installation_lock()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let first_host = tempfile::tempdir_in("/tmp")?;
        let second_host = tempfile::tempdir_in("/tmp")?;
        let socket = paths::socket(root.path())?;
        let name = socket.file_name().ok_or("missing socket filename")?;
        let shared_file = paths::file(&root.path().join("service.lock"))?;
        let _shared_lock = Flock::lock(shared_file, FlockArg::LockExclusiveNonblock)
            .map_err(|(_, error)| error)?;
        let _first_lock = service_lock(&first_host.path().join(name))?;
        let _second_lock = service_lock(&second_host.path().join(name))?;
        Ok(())
    }
}
