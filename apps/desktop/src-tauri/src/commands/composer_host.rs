use crate::{
    error::Result,
    state::{AppState, WindowState},
};
use remote_codex_client::application::composer_host::{Catalog, HostAction, HostResult};
use tauri::{State, WebviewWindow};

fn scope(
    owner: &WindowState,
    session: Option<String>,
    workspace: Option<String>,
) -> Result<Option<String>> {
    if let Some(id) = session {
        owner.session(&id)?;
        return Ok(Some(id));
    }
    if let Some(id) = workspace {
        owner.workspace(&id)?;
        return Ok(Some(format!("workspace:{id}")));
    }
    Ok(None)
}
#[tauri::command]
pub(crate) async fn host_catalog(
    window: WebviewWindow,
    state: State<'_, AppState>,
    session_id: Option<String>,
    context: Option<String>,
) -> Result<Catalog> {
    let owner = state.window(&window)?;
    let scope = scope(&owner, session_id, context)?;
    Ok(remote_codex_client::application::composer_host::catalog(scope.as_deref()).await?)
}
#[tauri::command]
pub(crate) async fn host_action(
    window: WebviewWindow,
    state: State<'_, AppState>,
    session_id: Option<String>,
    context: Option<String>,
    request: HostAction,
) -> Result<HostResult> {
    let owner = state.window(&window)?;
    // A workspace or session may have been released before its window cleans up
    // the host chat. The window-owned chat handle still validates the original scope.
    let scope = if matches!(request, HostAction::Close { .. }) {
        session_id.or_else(|| context.map(|id| format!("workspace:{id}")))
    } else {
        scope(&owner, session_id, context)?
    };
    Ok(owner.host_chats.action(scope.as_deref(), request).await?)
}
