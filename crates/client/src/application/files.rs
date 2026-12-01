mod read;

use super::{ServerService, State};
use crate::{
    ClientError, Result, connection::SshEndpoint, remote::Remote, store::ConnectionRecord,
    workspace_lock::WorkspaceLock,
};
use remote_codex_protocol::{
    DirectoryPage, FileRequest, Request, WORKSPACE_GIT_CAPABILITY,
    WORKSPACE_GIT_WORKTREE_CAPABILITY, WORKSPACE_REMOVE_RECURSIVE_CAPABILITY,
    WORKSPACE_SEARCH_CAPABILITY, WORKSPACE_TAIL_CAPABILITY, transfer::RootIdentity,
};
pub use remote_codex_protocol::{
    FileSearchPage, FileTailChunk, GitDiffPage, GitStatusReport, GitWorktreeResult,
    RemoveTreeResult, TextSearchPage,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub const MAX_ATTACHMENT_BYTES: usize = remote_codex_protocol::MAX_TEXT_FILE;

pub fn validate_attachment_image_header(header: &[u8], len: u64) -> Result<&'static str> {
    if len > MAX_ATTACHMENT_BYTES as u64 {
        return Err(ClientError::Argument("Images must be 4 MiB or smaller."));
    }
    match header {
        [137, b'P', b'N', b'G', 13, 10, 26, 10, ..] => Ok("png"),
        [255, 216, 255, ..] => Ok("jpg"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Ok("webp"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Ok("gif"),
        _ => Err(ClientError::Argument(
            "Choose a PNG, JPEG, WebP, or GIF image.",
        )),
    }
}

pub fn validate_attachment_image(bytes: &[u8]) -> Result<&'static str> {
    validate_attachment_image_header(bytes, bytes.len() as u64)
}

fn attachment_stem(name: &str) -> String {
    name.rsplit_once('.')
        .map_or(name, |(stem, _)| stem)
        .chars()
        .take(80)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Access to one remote directory, independent of saved workspaces.
#[derive(Clone)]
pub struct FileHandle(Arc<FileOwner>);
struct FileOwner {
    directory: std::path::PathBuf,
    remote: Arc<Remote>,
    path: String,
    root: Option<RootIdentity>,
    lock: WorkspaceLock,
    closed: AtomicBool,
    stream_workspace_text: AtomicBool,
    operations: tokio::sync::RwLock<()>,
}
/// The connection identity captured at the source of a native file window.
#[derive(Clone)]
pub struct FileServerBinding {
    id: String,
    endpoint: SshEndpoint,
    installation: String,
}

impl FileServerBinding {
    fn changed() -> ClientError {
        ClientError::RemoteFault(
            "FILE_SERVER_CHANGED".into(),
            "The file's server changed while opening. Open the file again from its current server."
                .into(),
            false,
        )
    }

    async fn record(&self, state: &State, server: &str) -> Result<ConnectionRecord> {
        let record = state
            .store
            .connection_by_id(&self.id)
            .await
            .map_err(|error| {
                if matches!(error, ClientError::NotFound) {
                    Self::changed()
                } else {
                    error
                }
            })?;
        if record.name != server || record.endpoint != self.endpoint {
            return Err(Self::changed());
        }
        Ok(record)
    }

    pub(super) fn check_remote(&self, remote: &Remote) -> Result<()> {
        if remote.server.id != self.id
            || remote.server.endpoint != self.endpoint
            || remote.identity.identity != self.installation
        {
            return Err(Self::changed());
        }
        Ok(())
    }
}

impl ServerService {
    pub async fn files(&self, server: &str, path: &str) -> Result<FileHandle> {
        FileHandle::open(&self.client, server, path).await
    }

    pub async fn bound_files(
        &self,
        server: &str,
        path: &str,
        binding: &FileServerBinding,
    ) -> Result<FileHandle> {
        FileHandle::open_with_binding(&self.client, server, path, Some(binding)).await
    }
}
impl FileHandle {
    pub(super) async fn open(client: &super::Client, server: &str, path: &str) -> Result<Self> {
        Self::open_with_binding(client, server, path, None).await
    }

    async fn open_with_binding(
        client: &super::Client,
        server: &str,
        path: &str,
        binding: Option<&FileServerBinding>,
    ) -> Result<Self> {
        let state = &client.0;
        state.ensure_open()?;
        let record = match binding {
            Some(binding) => binding.record(state, server).await?,
            None => state.store.find_connection(server).await?,
        };
        let (remote, hello) = state.connect_with_file_binding(record, binding).await?;
        if let Some(binding) = binding {
            // The saved endpoint may have changed while establishing the connection.
            binding.record(state, server).await?;
        }
        if !hello
            .capabilities
            .iter()
            .any(|v| v == remote_codex_protocol::WORKSPACE_FILES_CAPABILITY)
        {
            return Err(ClientError::RemoteFault(
                "SERVICE_UPDATE_REQUIRED".into(),
                "Reconnect after active work finishes to enable remote file access.".into(),
                false,
            ));
        }
        let result = remote
            .call(Request::Workspace { path: path.into() })
            .await?;
        let path = result["path"]
            .as_str()
            .ok_or(ClientError::RemoteResponse)?
            .to_owned();
        let root = serde_json::from_value(result["root"].clone())?;
        let lock = WorkspaceLock::acquire(&state.directory, &remote.server.id, Some(&path), false)?;
        let stream_workspace_text = AtomicBool::new(read::supports_stream(&hello));
        Ok(Self(Arc::new(FileOwner {
            directory: state.directory.clone(),
            remote,
            path,
            root,
            lock,
            closed: AtomicBool::new(false),
            stream_workspace_text,
            operations: tokio::sync::RwLock::new(()),
        })))
    }
    pub fn path(&self) -> &str {
        &self.0.path
    }
    pub fn server(&self) -> &str {
        &self.0.remote.server.name
    }
    pub fn hostname(&self) -> Option<&str> {
        self.0.remote.identity.hostname.as_deref()
    }
    pub(super) fn remote_identity(&self) -> &str {
        &self.0.remote.identity.identity
    }
    pub fn server_id(&self) -> &str {
        &self.0.remote.server.id
    }
    pub fn server_binding(&self) -> Result<FileServerBinding> {
        self.ensure_open()?;
        Ok(FileServerBinding {
            id: self.server_id().to_owned(),
            endpoint: self.0.remote.server.endpoint.clone(),
            installation: self.remote_identity().to_owned(),
        })
    }
    pub fn close(&self) {
        self.0.closed.store(true, Ordering::Release);
        self.0.lock.release();
    }
    pub async fn shutdown(&self) {
        self.close();
        let _drained = self.0.operations.write().await;
    }
    pub async fn list(&self, path: &str) -> Result<DirectoryPage> {
        let _guard = self.operation_lock().await?;
        Ok(serde_json::from_value(
            self.call(FileRequest::List { path: path.into() }).await?,
        )?)
    }
    pub async fn read_tail(
        &self,
        path: &str,
        max_bytes: u64,
        end_offset: Option<u64>,
    ) -> Result<FileTailChunk> {
        self.capability_call(
            WORKSPACE_TAIL_CAPABILITY,
            FileRequest::ReadTail {
                path: path.into(),
                max_bytes,
                end_offset,
            },
        )
        .await
    }

    /// Read a preview without exposing remote paths to the local WebView.
    pub async fn read_preview(&self, path: &str) -> Result<Vec<u8>> {
        let _guard = self.operation_lock().await?;
        self.0.remote.recover(false).await?;
        crate::transfers::preview::read(&self.0.remote, &self.0.path, self.0.root.clone(), path)
            .await
    }
    pub async fn write(&self, path: &str, text: &str, revision: Option<String>) -> Result<String> {
        self.write_binary(path, text.as_bytes(), revision).await
    }

    pub async fn upload_attachment(&self, name: &str, bytes: &[u8]) -> Result<String> {
        let extension = validate_attachment_image(bytes)?;
        for directory in [".remote-codex", ".remote-codex/attachments"] {
            if let Err(error) = self.create_directory(directory).await {
                // Existing directories are expected, including after a concurrent upload.
                if error.code() != "FILE_CREATE" || self.list(directory).await.is_err() {
                    return Err(error);
                }
            }
        }
        let stem = attachment_stem(name);
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| ClientError::Argument("The local clock is before the Unix epoch."))?
            .as_millis();
        let id = uuid::Uuid::new_v4();
        let path = format!(".remote-codex/attachments/{time}-{id}-{stem}.{extension}");
        self.write_binary(&path, bytes, None).await?;
        Ok(path)
    }

    async fn write_binary(
        &self,
        path: &str,
        bytes: &[u8],
        revision: Option<String>,
    ) -> Result<String> {
        let _guard = self.operation_lock().await?;
        if bytes.len() > remote_codex_protocol::MAX_TEXT_FILE {
            return Err(ClientError::Argument("File exceeds 4 MiB."));
        }
        let opened = self
            .call(FileRequest::BeginWrite {
                path: path.into(),
                revision,
                length: bytes.len() as u64,
            })
            .await?;
        let token = opened["token"]
            .as_str()
            .ok_or(ClientError::RemoteResponse)?
            .to_owned();
        let result = async {
            for (index, bytes) in bytes.chunks(remote_codex_protocol::FILE_CHUNK).enumerate() {
                self.call(FileRequest::WriteChunk {
                    token: token.clone(),
                    offset: (index * remote_codex_protocol::FILE_CHUNK) as u64,
                    bytes: bytes.into(),
                })
                .await?;
            }
            let value = self
                .call(FileRequest::CommitWrite {
                    token: token.clone(),
                })
                .await?;
            value["revision"]
                .as_str()
                .map(str::to_owned)
                .ok_or(ClientError::RemoteResponse)
        }
        .await;
        if result.is_err() {
            let _ = self.call(FileRequest::CancelWrite { token }).await;
        }
        result
    }
    pub async fn create_directory(&self, path: &str) -> Result<()> {
        let _guard = self.operation_lock().await?;
        self.call(FileRequest::CreateDirectory { path: path.into() })
            .await?;
        Ok(())
    }
    pub async fn rename(&self, path: &str, destination: &str) -> Result<()> {
        let _guard = self.operation_lock().await?;
        self.call(FileRequest::Rename {
            path: path.into(),
            destination: destination.into(),
        })
        .await?;
        Ok(())
    }
    pub async fn remove(&self, path: &str) -> Result<()> {
        let _guard = self.operation_lock().await?;
        self.call(FileRequest::Remove { path: path.into() }).await?;
        Ok(())
    }
    pub async fn find_files(
        &self,
        query: String,
        glob: Option<String>,
        limit: Option<u32>,
        cursor: Option<String>,
    ) -> Result<FileSearchPage> {
        self.capability_call(
            WORKSPACE_SEARCH_CAPABILITY,
            FileRequest::FindFiles {
                query,
                glob,
                limit,
                cursor,
            },
        )
        .await
    }
    pub async fn search_text(
        &self,
        query: String,
        glob: Option<String>,
        case_sensitive: bool,
        max_matches: Option<u32>,
        cursor: Option<String>,
    ) -> Result<TextSearchPage> {
        self.capability_call(
            WORKSPACE_SEARCH_CAPABILITY,
            FileRequest::SearchText {
                query,
                glob,
                case_sensitive,
                max_matches,
                cursor,
            },
        )
        .await
    }
    pub async fn git_status(&self) -> Result<GitStatusReport> {
        self.capability_call(WORKSPACE_GIT_CAPABILITY, FileRequest::GitStatus)
            .await
    }
    pub async fn git_diff(
        &self,
        path: Option<String>,
        staged: bool,
        context_lines: Option<u32>,
        cursor: Option<u64>,
    ) -> Result<GitDiffPage> {
        self.capability_call(
            WORKSPACE_GIT_CAPABILITY,
            FileRequest::GitDiff {
                path,
                staged,
                context_lines,
                cursor,
            },
        )
        .await
    }
    pub async fn git_worktree_add(
        &self,
        parent: String,
        name: String,
    ) -> Result<GitWorktreeResult> {
        self.capability_call(
            WORKSPACE_GIT_WORKTREE_CAPABILITY,
            FileRequest::GitWorktreeAdd { parent, name },
        )
        .await
    }
    pub async fn remove_tree(
        &self,
        path: String,
        expected_revision: Option<String>,
    ) -> Result<RemoveTreeResult> {
        self.capability_call(
            WORKSPACE_REMOVE_RECURSIVE_CAPABILITY,
            FileRequest::RemoveTree {
                path,
                expected_revision,
            },
        )
        .await
    }
    async fn capability_call<T: serde::de::DeserializeOwned>(
        &self,
        capability: &str,
        request: FileRequest,
    ) -> Result<T> {
        if !self
            .0
            .remote
            .identity
            .capabilities
            .iter()
            .any(|value| value == capability)
        {
            return Err(ClientError::RemoteFault(
                "SERVICE_UPDATE_REQUIRED".into(),
                format!("Reconnect after active work finishes to enable {capability}."),
                false,
            ));
        }
        let _guard = self.operation_lock().await?;
        Ok(serde_json::from_value(self.call(request).await?)?)
    }
    pub async fn terminal(&self, columns: u16, rows: u16) -> Result<super::ShellHandle> {
        self.ensure_open()?;
        let (_activity, guard) = self.operation_lock().await?;
        self.0.remote.recover(false).await?;
        super::shell::open(self.0.remote.clone(), &self.0.path, columns, rows, guard).await
    }
    fn ensure_open(&self) -> Result<()> {
        if self.0.closed.load(Ordering::Acquire) {
            Err(ClientError::Argument("File context is closed."))
        } else {
            Ok(())
        }
    }
    async fn operation_lock(
        &self,
    ) -> Result<(tokio::sync::RwLockReadGuard<'_, ()>, WorkspaceLock)> {
        let activity = self.0.operations.read().await;
        let guard = WorkspaceLock::acquire(
            &self.0.directory,
            &self.0.remote.server.id,
            Some(&self.0.path),
            false,
        )?;
        self.ensure_open()?;
        Ok((activity, guard))
    }
    async fn recover(&self) -> Result<remote_codex_protocol::Hello> {
        let hello = if self.0.closed.load(Ordering::Acquire) {
            // Draining accepted work must not open a fresh authentication prompt.
            self.0.remote.recover_silent().await
        } else {
            self.0.remote.recover(false).await
        }?;
        self.0
            .stream_workspace_text
            .store(read::supports_stream(&hello), Ordering::Relaxed);
        Ok(hello)
    }
    async fn call(&self, operation: FileRequest) -> Result<serde_json::Value> {
        self.recover().await?;
        self.call_file(operation).await
    }
    async fn call_file(&self, operation: FileRequest) -> Result<serde_json::Value> {
        self.0
            .remote
            .call(Request::WorkspaceFiles {
                workspace: self.0.path.clone(),
                expected_root: self.0.root.clone(),
                operation,
            })
            .await
    }
}

#[cfg(test)]
mod tests;
