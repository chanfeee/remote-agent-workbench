use crate::{
    error::{Error, Result},
    state::{AppState, unavailable},
};
use remote_codex_client::application::*;
use serde::Deserialize;
use std::{io, path::PathBuf};
use tauri::{Manager, State, WebviewWindow};
use tokio::io::AsyncReadExt;

#[tauri::command]
pub(crate) async fn file_preview_read(
    window: WebviewWindow,
    state: State<'_, AppState>,
    operation_id: String,
    context: String,
    path: String,
) -> Result<tauri::ipc::Response> {
    let owner = state.window(&window)?;
    let files = owner.files(&context)?;
    crate::state::operation(&owner, operation_id, async {
        Ok(tauri::ipc::Response::new(files.read_preview(&path).await?))
    })
    .await
}

#[tauri::command]
pub(crate) async fn file_list(
    window: WebviewWindow,
    state: State<'_, AppState>,
    context: String,
    path: String,
) -> Result<DirectoryPage> {
    Ok(state.window(&window)?.files(&context)?.list(&path).await?)
}
#[tauri::command]
pub(crate) async fn file_read(
    window: WebviewWindow,
    state: State<'_, AppState>,
    context: String,
    path: String,
) -> Result<TextFile> {
    Ok(state.window(&window)?.files(&context)?.read(&path).await?)
}
#[tauri::command]
pub(crate) async fn file_read_tail(
    window: WebviewWindow,
    state: State<'_, AppState>,
    context: String,
    path: String,
    max_bytes: u64,
    end_offset: Option<u64>,
) -> Result<FileTailChunk> {
    Ok(state
        .window(&window)?
        .files(&context)?
        .read_tail(&path, max_bytes, end_offset)
        .await?)
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum AttachmentInput {
    Image { name: String, bytes: Vec<u8> },
    Drop { token: String },
}

#[tauri::command]
pub(crate) async fn file_upload_attachment(
    window: WebviewWindow,
    state: State<'_, AppState>,
    context: String,
    input: AttachmentInput,
) -> Result<Vec<String>> {
    let owner = state.window(&window)?;
    let files = owner.files(&context)?;
    match input {
        AttachmentInput::Image { name, bytes } => {
            Ok(vec![files.upload_attachment(&name, &bytes).await?])
        }
        AttachmentInput::Drop { token } => {
            let attachments = validate_dropped_attachments(owner.grants.take(&token)?).await?;
            let mut uploaded = Vec::with_capacity(attachments.len());
            let result = async {
                for (path, name) in attachments {
                    let file = tokio::fs::File::open(path)
                        .await
                        .map_err(attachment_read_error)?;
                    let mut bytes = Vec::new();
                    file.take(MAX_ATTACHMENT_BYTES as u64 + 1)
                        .read_to_end(&mut bytes)
                        .await
                        .map_err(attachment_read_error)?;
                    uploaded.push(files.upload_attachment(&name, &bytes).await?);
                }
                Ok(())
            }
            .await;
            if let Err(error) = result {
                for path in &uploaded {
                    let _ = files.remove(path).await;
                }
                return Err(error);
            }
            Ok(uploaded)
        }
    }
}

fn attachment_read_error(_: io::Error) -> Error {
    Error::new("ATTACHMENT_READ", "Cannot read the dropped image.")
}

async fn validate_dropped_attachments(paths: Vec<PathBuf>) -> Result<Vec<(PathBuf, String)>> {
    let mut attachments = Vec::with_capacity(paths.len());
    for path in paths {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| Error::new("ATTACHMENT_NAME", "This image filename is not supported."))?
            .to_owned();
        let metadata = tokio::fs::metadata(&path)
            .await
            .map_err(attachment_read_error)?;
        if !metadata.is_file() || metadata.len() > MAX_ATTACHMENT_BYTES as u64 {
            return Err(Error::new("ATTACHMENT_SIZE", "Choose images up to 4 MiB."));
        }
        let mut file = tokio::fs::File::open(&path)
            .await
            .map_err(attachment_read_error)?;
        let mut header = [0; 12];
        let header_len = metadata.len().min(header.len() as u64) as usize;
        file.read_exact(&mut header[..header_len])
            .await
            .map_err(attachment_read_error)?;
        validate_attachment_image_header(&header[..header_len], metadata.len())?;
        attachments.push((path, name));
    }
    Ok(attachments)
}

#[tauri::command]
pub(crate) async fn file_write(
    window: WebviewWindow,
    state: State<'_, AppState>,
    context: String,
    path: String,
    text: String,
    revision: Option<String>,
) -> Result<String> {
    Ok(state
        .window(&window)?
        .files(&context)?
        .write(&path, &text, revision)
        .await?)
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(crate) enum FileChange {
    Directory { path: String },
    Remove { path: String },
    Rename { path: String, destination: String },
}
#[tauri::command]
pub(crate) async fn file_change(
    window: WebviewWindow,
    state: State<'_, AppState>,
    context: String,
    change: FileChange,
) -> Result<()> {
    let handle = state.window(&window)?.files(&context)?;
    match change {
        FileChange::Directory { path } => handle.create_directory(&path).await?,
        FileChange::Remove { path } => handle.remove(&path).await?,
        FileChange::Rename { path, destination } => {
            handle.rename(&path, &destination).await?;
            let absolute = |path: &str| format!("{}/{}", handle.path().trim_end_matches('/'), path);
            state.broadcast(crate::events::Event::FileRelocated {
                server: handle.server().into(),
                source: absolute(&path),
                destination: absolute(&destination),
                context,
            });
        }
    }
    Ok(())
}
#[tauri::command]
pub(crate) async fn project_mcp(
    window: WebviewWindow,
    state: State<'_, AppState>,
    workspace: String,
    servers: Option<Vec<ProjectMcpServer>>,
    revision: Option<String>,
) -> Result<ProjectMcpConfig> {
    let handle = state.window(&window)?.workspace(&workspace)?;
    Ok(if let Some(servers) = servers {
        handle.save_project_mcp(servers, revision).await?
    } else {
        handle.project_mcp().await?
    })
}

#[tauri::command]
pub(crate) async fn file_find(
    window: WebviewWindow,
    state: State<'_, AppState>,
    context: String,
    query: String,
    glob: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
) -> Result<FileSearchPage> {
    Ok(state
        .window(&window)?
        .files(&context)?
        .find_files(query, glob, limit, cursor)
        .await?)
}

#[tauri::command]
pub(crate) async fn file_search(
    window: WebviewWindow,
    context: String,
    query: String,
    glob: Option<String>,
    case_sensitive: bool,
    max_matches: Option<u32>,
    cursor: Option<String>,
) -> Result<TextSearchPage> {
    let state = window.try_state::<AppState>().ok_or_else(unavailable)?;
    Ok(state
        .window(&window)?
        .files(&context)?
        .search_text(query, glob, case_sensitive, max_matches, cursor)
        .await?)
}

#[tauri::command]
pub(crate) async fn file_git_status(
    window: WebviewWindow,
    state: State<'_, AppState>,
    context: String,
) -> Result<GitStatusReport> {
    Ok(state.window(&window)?.files(&context)?.git_status().await?)
}

#[tauri::command]
pub(crate) async fn file_git_diff(
    window: WebviewWindow,
    state: State<'_, AppState>,
    context: String,
    path: Option<String>,
    staged: bool,
    context_lines: Option<u32>,
    cursor: Option<u64>,
) -> Result<GitDiffPage> {
    Ok(state
        .window(&window)?
        .files(&context)?
        .git_diff(path, staged, context_lines, cursor)
        .await?)
}

#[tauri::command]
pub(crate) async fn file_git_worktree_add(
    window: WebviewWindow,
    state: State<'_, AppState>,
    operation_id: String,
    session_id: String,
    browser: String,
    parent: String,
    name: String,
) -> Result<GitWorktreeResult> {
    let owner = state.window(&window)?;
    let session = owner.session(&session_id)?;
    let browser = owner
        .browsers
        .lock()
        .map_err(|_| unavailable())?
        .get(&browser)
        .cloned()
        .ok_or_else(unavailable)?;
    if browser.server() != session.server() {
        return Err(Error::new(
            "SERVER_MISMATCH",
            "Choose the destination on the same remote server as this session.",
        ));
    }
    // Confirm that the picker still has an open lease and the selected remote
    // parent remains a directory before invoking Git.
    browser.list(&parent).await?;
    let files = owner
        .client
        .servers()
        .files(session.server(), &session.session().cwd)
        .await?;
    crate::state::operation(&owner, operation_id, async {
        Ok(files.git_worktree_add(parent, name).await?)
    })
    .await
}

#[tauri::command]
pub(crate) async fn file_remove_tree(
    window: WebviewWindow,
    state: State<'_, AppState>,
    context: String,
    path: String,
    expected_revision: Option<String>,
) -> Result<RemoveTreeResult> {
    Ok(state
        .window(&window)?
        .files(&context)?
        .remove_tree(path, expected_revision)
        .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn drop_prevalidation_rejects_a_mixed_batch() -> Result<()> {
        let root = std::env::temp_dir().join(format!("rc-attachments-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir(&root).await?;
        let valid = root.join("valid.png");
        let invalid = root.join("invalid.png");
        let validated = async {
            tokio::fs::write(&valid, b"\x89PNG\r\n\x1a\n").await?;
            tokio::fs::write(&invalid, b"not an image").await?;
            let single = validate_dropped_attachments(vec![valid.clone()]).await?;
            let mixed = validate_dropped_attachments(vec![valid.clone(), invalid]).await;
            Ok::<_, Error>((single, mixed))
        }
        .await;
        tokio::fs::remove_dir_all(root).await?;
        let (single, mixed) = validated?;
        assert_eq!(single, [(valid, "valid.png".into())]);
        assert!(mixed.is_err());
        Ok(())
    }
}
