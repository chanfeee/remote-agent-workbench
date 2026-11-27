use crate::{
    error::Result,
    state::{AppState, operation, unavailable},
};
use remote_codex_client::application::{ExtensionCatalog, ExtensionRouteChange, ExtensionScope};
use serde::Deserialize;
use tauri::{State, WebviewWindow};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SettingsScope {
    Global,
    Server,
    Workspace,
}

#[tauri::command]
pub(crate) async fn extension_catalog(
    window: WebviewWindow,
    state: State<'_, AppState>,
    operation_id: String,
    server: Option<String>,
    workspace: Option<String>,
) -> Result<ExtensionCatalog> {
    let context = state.window(&window)?;
    let workspace = workspace.map(|id| context.workspace(&id)).transpose()?;
    let server = workspace.as_ref().map(|w| w.server()).or(server.as_deref());
    operation(&context, operation_id, async {
        Ok(context
            .client
            .extension_catalog(server, workspace.as_ref().map(|w| w.path()))
            .await?)
    })
    .await
}

#[tauri::command]
pub(crate) async fn save_extension_routes(
    window: WebviewWindow,
    state: State<'_, AppState>,
    operation_id: String,
    scope: SettingsScope,
    server: Option<String>,
    workspace: Option<String>,
    changes: Vec<ExtensionRouteChange>,
) -> Result<()> {
    let context = state.window(&window)?;
    let scope = match scope {
        SettingsScope::Global => ExtensionScope::Global,
        SettingsScope::Server => ExtensionScope::Server {
            server: server.ok_or_else(unavailable)?,
        },
        SettingsScope::Workspace => {
            let workspace = workspace.ok_or_else(unavailable)?;
            let handle = context.workspace(&workspace)?;
            ExtensionScope::Workspace {
                server: handle.server().into(),
                path: handle.path().into(),
            }
        }
    };
    operation(&context, operation_id, async {
        Ok(context
            .client
            .save_extension_routes(scope, &changes)
            .await?)
    })
    .await
}
