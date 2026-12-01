use super::FileHandle;
use crate::{ClientError, Result};
use remote_codex_protocol::{
    FILE_CHUNK, FileChunk, FileRequest, Hello, MAX_TEXT_FILE, Request, TEXT_STREAM_BUSY, TextFile,
    WORKSPACE_TEXT_STREAM_CAPABILITY, transfer::RootIdentity,
};
use std::sync::atomic::Ordering;

impl FileHandle {
    pub async fn read(&self, path: &str) -> Result<TextFile> {
        let _guard = self.operation_lock().await?;
        let remote = &self.0.remote;
        let root = self.0.root.as_ref();
        if let Some(root) = root
            && self.0.stream_workspace_text.load(Ordering::Relaxed)
            && remote.ssh.healthy()
        {
            match self.read_stream(path, root).await {
                Ok(Some(file)) => return Ok(file),
                Ok(None) => return self.read_legacy(path).await,
                // The read validates installation and workspace identity. A
                // separate Hello is needed for recovery or renegotiation.
                Err(error) if crate::remote::recovery::transient(&error) => {}
                Err(error) => return Err(error),
            }
        }
        let hello = self.recover().await?;
        if let Some(root) = root
            && supports_stream(&hello)
            && let Some(file) = self.read_stream(path, root).await?
        {
            return Ok(file);
        }
        self.read_legacy(path).await
    }

    async fn read_stream(&self, path: &str, root: &RootIdentity) -> Result<Option<TextFile>> {
        let remote = &self.0.remote;
        let result = remote
            .channel()
            .await?
            .read_workspace_text(
                &remote.profile,
                Request::WorkspaceText {
                    workspace: self.0.path.clone(),
                    expected_root: root.clone(),
                    path: path.into(),
                },
            )
            .await;
        if result
            .as_ref()
            .is_err_and(|error| error.code() == TEXT_STREAM_BUSY)
        {
            // Admission was declined before any file I/O. The legacy path
            // uses the same root and installation identity in every request.
            return Ok(None);
        }
        let (text, revision) = result.map_err(|error| match error.code() {
            "FILE_TEXT_UTF8" => ClientError::Argument("The editor supports UTF-8 text files."),
            "FILE_TEXT_BINARY" => {
                ClientError::Argument("Binary files cannot be opened in the text editor.")
            }
            _ => error,
        })?;
        Ok(Some(TextFile {
            path: path.into(),
            text,
            revision,
        }))
    }

    async fn read_legacy(&self, path: &str) -> Result<TextFile> {
        let mut bytes = Vec::new();
        let mut revision = None;
        let mut recovered = false;
        loop {
            let request = FileRequest::Read {
                path: path.into(),
                offset: bytes.len() as u64,
                revision: revision.clone(),
            };
            let response = match self.call_file(request.clone()).await {
                Err(error) if !recovered && crate::remote::recovery::transient(&error) => {
                    recovered = true;
                    self.recover().await?;
                    // Resume with the same offset and expected revision.
                    self.call_file(request).await?
                }
                result => result?,
            };
            let chunk: FileChunk = serde_json::from_value(response)?;
            if chunk.length > MAX_TEXT_FILE as u64
                || chunk.bytes.len() > FILE_CHUNK
                || (chunk.bytes.is_empty() && bytes.len() as u64 != chunk.length)
            {
                return Err(ClientError::RemoteResponse);
            }
            revision = Some(chunk.revision);
            bytes.extend(chunk.bytes);
            if bytes.len() as u64 == chunk.length {
                break;
            }
            if bytes.len() as u64 > chunk.length {
                return Err(ClientError::RemoteResponse);
            }
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| ClientError::Argument("The editor supports UTF-8 text files."))?;
        if text.contains('\0') {
            return Err(ClientError::Argument(
                "Binary files cannot be opened in the text editor.",
            ));
        }
        Ok(TextFile {
            path: path.into(),
            text,
            revision: revision.ok_or(ClientError::RemoteResponse)?,
        })
    }
}

pub(super) fn supports_stream(hello: &Hello) -> bool {
    hello
        .capabilities
        .iter()
        .any(|name| name == WORKSPACE_TEXT_STREAM_CAPABILITY)
}
