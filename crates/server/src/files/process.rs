use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use std::{
    io::{self, ErrorKind, Read},
    process::{Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(super) struct Output {
    pub bytes: Vec<u8>,
    // A bounded read stops the child before it can return an exit status.
    pub status: Option<ExitStatus>,
}

pub(super) fn capture(
    command: &mut Command,
    mut skip: u64,
    limit: usize,
    deadline: Instant,
) -> io::Result<Option<Output>> {
    let mut child = match command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let result = (|| {
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing subprocess stdout pipe"))?;
        fcntl_setfl(&stdout, fcntl_getfl(&stdout)? | OFlags::NONBLOCK)?;
        let mut bytes = Vec::new();
        let mut buffer = [0; 16 * 1024];
        let mut eof = false;
        while Instant::now() < deadline && bytes.len() <= limit {
            if eof {
                if let Some(status) = child.try_wait()? {
                    return Ok(Output {
                        bytes,
                        status: Some(status),
                    });
                }
            } else {
                match stdout.read(&mut buffer) {
                    Ok(0) => {
                        eof = true;
                        continue;
                    }
                    Ok(read) => {
                        let start = skip.min(read as u64) as usize;
                        skip -= start as u64;
                        let end = read.min(start + limit + 1 - bytes.len());
                        bytes.extend_from_slice(&buffer[start..end]);
                        continue;
                    }
                    Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                    Err(error) => return Err(error),
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
        bytes.truncate(limit);
        Ok(Output {
            bytes,
            status: None,
        })
    })();
    if !matches!(
        &result,
        Ok(Output {
            status: Some(_),
            ..
        })
    ) {
        let _ = child.kill();
        child.wait()?;
    }
    result.map(Some)
}
