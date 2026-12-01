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

#[tauri::command]
pub(crate) async fn composer_catalog(
    window: WebviewWindow,
    state: State<'_, AppState>,
    session_id: Option<String>,
    context: Option<String>,
    kind: remote_codex_client::application::CatalogKind,
) -> Result<remote_codex_client::application::ComposerCatalog> {
    use remote_codex_client::application::CatalogKind;
    let owner = state.window(&window)?;
    if let Some(id) = session_id {
        return Ok(owner.session(&id)?.composer_catalog(kind).await?);
    }
    let scope = context.as_ref().map(|id| format!("workspace:{id}"));
    let workspace = context.map(|id| owner.workspace(&id)).transpose()?;
    if kind == CatalogKind::Skills {
        return Ok(owner
            .client
            .draft_skills(
                workspace.as_ref().map(|w| w.server()),
                workspace.as_ref().map(|w| w.path()),
            )
            .await?);
    }
    let mut native = owner.native.lock().await;
    if native.is_none() {
        *native = Some(owner.client.native().open().await?);
    }
    Ok(owner
        .client
        .draft_mentions(
            native.as_ref().ok_or_else(unavailable)?,
            workspace.as_ref(),
            scope.as_deref(),
        )
        .await?)
}

#[tauri::command]
pub(crate) async fn composer_prompts(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Vec<remote_codex_client::application::CustomPrompt>> {
    Ok(state.window(&window)?.client.custom_prompts().await?)
}
