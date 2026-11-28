use crate::{
    error::Result,
    state::{AppState, operation},
};
use remote_codex_client::application::ServerAuthentication;
use serde::Deserialize;
use tauri::{State, WebviewWindow};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(crate) enum Change {
    ForgetPassword,
}
#[tauri::command]
pub(crate) async fn server_authentication(
    window: WebviewWindow,
    state: State<'_, AppState>,
    operation_id: String,
    name: String,
    change: Option<Change>,
) -> Result<ServerAuthentication> {
    let context = state.window(&window)?;
    operation(&context, operation_id, async {
        let servers = context.client.servers();
        if let Some(Change::ForgetPassword) = change {
            servers.forget_password(&name).await?;
        }
        Ok(servers.authentication(&name).await?)
    })
    .await
}
