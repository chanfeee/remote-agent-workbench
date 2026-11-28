//! Standalone peer for exercising replacement without a real Codex process.
use std::{
    env,
    fs::OpenOptions,
    io::{BufRead, BufReader, Write},
    os::unix::{fs::OpenOptionsExt, net::UnixListener},
    path::PathBuf,
    process::{Command, Stdio},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--fixture-executor")) {
        std::io::copy(&mut std::io::stdin(), &mut std::io::sink())?;
        return Ok(());
    }
    let root = PathBuf::from(env::args_os().nth(2).ok_or("state missing")?);
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(root.join("service.lock"))?;
    lock.lock()?;
    let socket = env::var_os("RC_TEST_SOCKET").ok_or("socket missing")?;
    let response = env::var("RC_TEST_RESPONSE")?;
    let _executor_stdin = if env::var("RC_TEST_EXECUTOR").as_deref() == Ok("1") {
        Command::new(env::current_exe()?)
            .arg("--fixture-executor")
            .stdin(Stdio::piped())
            .spawn()?
            .stdin
    } else {
        None
    };
    let listener = UnixListener::bind(socket)?;
    for stream in listener.incoming() {
        let mut stream = stream?;
        let mut request = String::new();
        if BufReader::new(&mut stream).read_line(&mut request)? == 0 {
            continue;
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join("requests.jsonl"))?
            .write_all(request.as_bytes())?;
        if response == "closed" {
            continue;
        }
        if response == "timeout" {
            std::thread::sleep(std::time::Duration::from_secs(4));
            continue;
        }
        let reply = if request.contains(r#""method":"prepare_update""#) {
            r#"{"type":"result","data":{}}"#
        } else {
            &response
        };
        stream.write_all(reply.as_bytes())?;
        stream.write_all(b"\n")?;
    }
    Ok(())
}
