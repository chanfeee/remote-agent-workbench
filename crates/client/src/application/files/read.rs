use super::FileHandle;
use crate::{ClientError, Result};
use remote_codex_protocol::{
    FILE_CHUNK, FileChunk, FileRequest, Hello, MAX_TEXT_FILE, Request, TextFile,
    WORKSPACE_TEXT_STREAM_CAPABILITY, transfer::RootIdentity,
};

impl FileHandle {
    pub async fn read(&self, path: &str) -> Result<TextFile> {
        let _guard = self.operation_lock().await?;
        let remote = &self.0.remote;
        let root = self.0.root.as_ref();
        if let Some(root) = root
            && supports_stream(&remote.identity)
            && remote.ssh.healthy()
        {
            match self.read_stream(path, root).await {
                // The read validates installation and workspace identity. A
                // separate Hello is needed for recovery or renegotiation.
                Err(error) if crate::remote::recovery::transient(&error) => {}
                result => return result,
            }
        }
        let hello = self.recover().await?;
        if let Some(root) = root
            && supports_stream(&hello)
        {
            return self.read_stream(path, root).await;
        }
        self.read_legacy(path).await
    }

    async fn read_stream(&self, path: &str, root: &RootIdentity) -> Result<TextFile> {
        let remote = &self.0.remote;
        let (text, revision) = remote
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
            .await
            .map_err(|error| match error.code() {
                "FILE_TEXT_UTF8" => ClientError::Argument("The editor supports UTF-8 text files."),
                "FILE_TEXT_BINARY" => {
                    ClientError::Argument("Binary files cannot be opened in the text editor.")
                }
                _ => error,
            })?;
        Ok(TextFile {
            path: path.into(),
            text,
            revision,
        })
    }

    async fn read_legacy(&self, path: &str) -> Result<TextFile> {
        let mut bytes = Vec::new();
        let mut revision = None;
        loop {
            let chunk: FileChunk = serde_json::from_value(
                self.call_file(FileRequest::Read {
                    path: path.into(),
                    offset: bytes.len() as u64,
                    revision: revision.clone(),
                })
                .await?,
            )?;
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

fn supports_stream(hello: &Hello) -> bool {
    hello
        .capabilities
        .iter()
        .any(|name| name == WORKSPACE_TEXT_STREAM_CAPABILITY)
}
