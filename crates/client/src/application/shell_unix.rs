use super::{ShellEvent, dimensions};
use crate::{ClientError, Result, workspace_lock::WorkspaceLock};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize};
use std::{
    io::{Read, Write},
    sync::Mutex,
};
use tokio::sync::mpsc;

pub(super) struct OpenSshShell {
    workspace_lock: WorkspaceLock,
    master: Mutex<Box<dyn MasterPty + Send>>,
    input: Mutex<Box<dyn Write + Send>>,
    child: Mutex<Box<dyn Child + Send + Sync>>,
    events: tokio::sync::Mutex<mpsc::Receiver<ShellEvent>>,
    closed: std::sync::atomic::AtomicBool,
}

pub(super) fn open_command(
    ssh: tokio::process::Command,
    columns: u16,
    rows: u16,
    workspace_lock: WorkspaceLock,
) -> Result<OpenSshShell> {
    let native = ssh.as_std();
    let mut command = CommandBuilder::new(native.get_program());
    command.args(native.get_args());
    for (name, value) in native.get_envs() {
        if let Some(value) = value {
            command.env(name, value);
        }
    }
    command.env("TERM", "xterm-256color");
    let pair = portable_pty::native_pty_system()
        .openpty(size(columns, rows)?)
        .map_err(pty_error)?;
    let child = pair.slave.spawn_command(command).map_err(pty_error)?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(pty_error)?;
    let input = pair.master.take_writer().map_err(pty_error)?;
    let (sender, events) = mpsc::channel(64);
    std::thread::spawn(move || {
        let mut buffer = vec![0; 16384];
        while let Ok(count) = reader.read(&mut buffer) {
            if count == 0 {
                break;
            }
            if sender
                .blocking_send(ShellEvent::Output {
                    bytes: buffer[..count].into(),
                })
                .is_err()
            {
                break;
            }
        }
        let _ = sender.blocking_send(ShellEvent::Closed { code: None });
    });
    Ok(OpenSshShell {
        workspace_lock,
        master: Mutex::new(pair.master),
        input: Mutex::new(input),
        child: Mutex::new(child),
        events: tokio::sync::Mutex::new(events),
        closed: std::sync::atomic::AtomicBool::new(false),
    })
}

impl OpenSshShell {
    pub(super) fn is_closed(&self) -> bool {
        self.closed.load(std::sync::atomic::Ordering::Acquire)
    }
    pub(super) async fn next(&self) -> Option<ShellEvent> {
        self.events.lock().await.recv().await
    }
    pub(super) fn write(&self, bytes: &[u8]) -> Result<()> {
        if bytes.len() > 65536 || self.is_closed() {
            return Err(ClientError::Argument(
                "Terminal is closed or input is too large.",
            ));
        }
        let mut input = self.input.lock().map_err(|_| ClientError::RemoteResponse)?;
        input.write_all(bytes)?;
        input.flush()?;
        Ok(())
    }
    pub(super) fn resize(&self, columns: u16, rows: u16) -> Result<()> {
        self.master
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?
            .resize(size(columns, rows)?)
            .map_err(pty_error)
    }
    pub(super) fn close(&self) {
        if !self.closed.swap(true, std::sync::atomic::Ordering::AcqRel) {
            if let Ok(mut child) = self.child.lock() {
                let _ = child.kill();
                let _ = child.wait();
            }
            self.workspace_lock.release();
        }
    }
}
impl Drop for OpenSshShell {
    fn drop(&mut self) {
        self.close();
    }
}
fn size(cols: u16, rows: u16) -> Result<PtySize> {
    dimensions(cols, rows)?;
    Ok(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    })
}
fn pty_error(error: impl std::fmt::Display) -> ClientError {
    std::io::Error::other(error.to_string()).into()
}
