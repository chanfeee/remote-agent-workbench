use crate::{
    error::Result,
    state::{AppState, operation},
};
use remote_codex_client::application::{
    Session, SessionSyncEntry, SyncPullConflict, SyncedSessionManifest,
};
use tauri::{State, WebviewWindow};

#[tauri::command]
pub(crate) async fn session_sync_list(
    window: WebviewWindow,
    state: State<'_, AppState>,
    operation_id: String,
    server: String,
    workspace: Option<String>,
) -> Result<Vec<SessionSyncEntry>> {
    let context = state.window(&window)?;
    operation(&context, operation_id, async {
        Ok(context
            .client
            .session_sync()
            .list(&server, workspace.as_deref())
            .await?)
    })
    .await
}

#[tauri::command]
pub(crate) async fn session_sync_push(
    window: WebviewWindow,
    state: State<'_, AppState>,
    operation_id: String,
    server: String,
    session_id: String,
) -> Result<SyncedSessionManifest> {
    let context = state.window(&window)?;
    operation(&context, operation_id, async {
        Ok(context
            .client
            .session_sync()
            .push(&server, &session_id)
            .await?)
    })
    .await
}

#[tauri::command]
pub(crate) async fn session_sync_pull(
    window: WebviewWindow,
    state: State<'_, AppState>,
    operation_id: String,
    server: String,
    session_id: String,
    conflict: Option<SyncPullConflict>,
    expected_revision: Option<u64>,
) -> Result<Session> {
    let context = state.window(&window)?;
    let session = operation(&context, operation_id, async {
        Ok(context
            .client
            .session_sync()
            .pull(&server, &session_id, conflict, expected_revision)
            .await?)
    })
    .await?;
    state.changed();
    Ok(session)
}
