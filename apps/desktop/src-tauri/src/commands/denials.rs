use crate::{error::Result, state::AppState};
use remote_codex_client::application::GuardianDeniedAction;
use tauri::{State, WebviewWindow};

#[tauri::command]
pub(crate) fn session_denials(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<GuardianDeniedAction>> {
    let context = state.window(&window)?;
    Ok(context.session(&id)?.denied_actions()?)
}

#[tauri::command]
pub(crate) async fn session_approve_denial(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    review_id: String,
) -> Result<()> {
    let context = state.window(&window)?;
    context
        .session(&id)?
        .approve_denied_action(&review_id)
        .await?;
    state.changed();
    Ok(())
}
