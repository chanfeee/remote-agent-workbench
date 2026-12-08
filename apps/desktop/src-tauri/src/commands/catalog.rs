use crate::{
    error::Result,
    state::{AppState, Event, WindowState, operation, unavailable},
};
use remote_codex_client::application::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::{Manager, State, WebviewWindow, ipc::Channel};

#[derive(Serialize)]
pub(crate) struct Catalog {
    servers: Vec<ServerSummary>,
    workspaces: Vec<Workspace>,
    sessions: Vec<CachedSession>,
    live: Vec<LiveSession>,
    open_session_ids: Vec<String>,
}
#[derive(Serialize)]
pub(crate) struct LiveSession {
    session: Session,
    server: String,
    settings: ConfirmedSettings,
}

#[tauri::command]
pub(crate) async fn attach(
    window: WebviewWindow,
    state: State<'_, AppState>,
    channel: Channel<Event>,
) -> Result<Option<super::window::WindowTarget>> {
    let _gate = state.initialization.lock().await;
    if let Ok(context) = state.window(&window) {
        context.attach_channel(channel)?;
    } else {
        let preferences = super::window::load_preferences(&window)?;
        let local_extensions =
            super::window::preferences_root(&window)?.join("local-extensions.json");
        let file_server_binding = match state
            .startup_targets
            .lock()
            .map_err(|_| unavailable())?
            .get(window.label())
        {
            Some(target) => target.file_server_binding()?,
            None => None,
        };
        let context = Arc::new(
            Box::pin(WindowState::new(
                channel,
                preferences.codex_program.map(Into::into),
                local_extensions,
                file_server_binding,
            ))
            .await?,
        );
        if window
            .app_handle()
            .get_webview_window(window.label())
            .is_none()
        {
            Box::pin(context.close()).await;
            return Err(unavailable());
        }
        state
            .windows
            .lock()
            .map_err(|_| unavailable())?
            .insert(window.label().into(), context);
    }
    let mut targets = state.startup_targets.lock().map_err(|_| unavailable())?;
    if targets
        .get(window.label())
        .is_some_and(super::window::WindowTarget::is_content)
    {
        Ok(targets.get(window.label()).cloned())
    } else {
        Ok(targets.remove(window.label()))
    }
}
#[tauri::command]
pub(crate) async fn catalog(
    window: WebviewWindow,
    state: State<'_, AppState>,
    archived: bool,
) -> Result<Catalog> {
    let context = state.window(&window)?;
    let servers = context.client.servers().saved().await?;
    let workspaces = context.client.workspaces().list().await?;
    let sessions = context.client.sessions().list(None, archived).await?;
    let live = context
        .sessions
        .lock()
        .map_err(|_| unavailable())?
        .values()
        .map(|s| {
            Ok(LiveSession {
                session: sessions
                    .iter()
                    .find(|entry| entry.session.id == s.session().id)
                    .map(|entry| entry.session.clone())
                    .unwrap_or_else(|| s.session().clone()),
                server: s.server().into(),
                settings: s.current_settings()?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Catalog {
        servers,
        workspaces,
        sessions,
        live,
        open_session_ids: state.open_session_ids()?,
    })
}

#[derive(Deserialize)]
pub(crate) struct ServerInput {
    name: String,
    address: String,
    port: Option<u16>,
    settings: Vec<(String, String)>,
}
#[tauri::command]
pub(crate) async fn server_save(
    window: WebviewWindow,
    state: State<'_, AppState>,
    operation_id: String,
    input: ServerInput,
) -> Result<ServerSummary> {
    let context = state.window(&window)?;
    let result = operation(&context, operation_id, async {
        Ok(context
            .client
            .servers()
            .add(AddServer {
                name: input.name,
                address: input.address,
                port: input.port,
                password: None,
                settings: input.settings,
            })
            .await?)
    })
    .await;
    state.changed();
    result
}
#[tauri::command]
pub(crate) async fn server_trust_identity(
    window: WebviewWindow,
    state: State<'_, AppState>,
    operation_id: String,
    name: String,
) -> Result<TrustedIdentity> {
    let context = state.window(&window)?;
    let result = operation(&context, operation_id, async {
        let server = context.client.servers().find(&name).await?;
        let windows = state.window_snapshot()?;
        close_server_files(&windows, &name).await?;
        synchronize_server_caches(&windows, None, &server.id, None).await?;
        state.broadcast(Event::ServerInvalidated {
            server_id: server.id,
            server: name.clone(),
            next_name: Some(name.clone()),
            endpoint_changed: true,
        });
        Ok(context.client.servers().trust_identity(&name).await?)
    })
    .await;
    state.changed();
    result
}
#[tauri::command]
pub(crate) async fn server_update(
    window: WebviewWindow,
    state: State<'_, AppState>,
    name: String,
    next_name: String,
    address: String,
    port: Option<u16>,
) -> Result<ServerSummary> {
    let context = state.window(&window)?;
    let servers = context.client.servers();
    let previous = servers.find(&name).await?;
    let server = servers.update(&name, &next_name, &address, port).await?;
    let endpoint_changed = previous.endpoint != server.endpoint;
    let windows = state.window_snapshot()?;
    close_server_files(&windows, &name).await?;
    synchronize_server_caches(
        &windows,
        Some(&context),
        &server.id,
        (!endpoint_changed).then_some(server.name.as_str()),
    )
    .await?;
    state.broadcast(Event::ServerInvalidated {
        server_id: server.id.clone(),
        server: name,
        next_name: Some(server.name.clone()),
        endpoint_changed,
    });
    state.changed();
    Ok(server)
}
#[tauri::command]
pub(crate) async fn server_remove(
    window: WebviewWindow,
    state: State<'_, AppState>,
    name: String,
) -> Result<()> {
    let context = state.window(&window)?;
    let servers = context.client.servers();
    let server = servers.find(&name).await?;
    let windows = state.window_snapshot()?;
    close_server_files(&windows, &name).await?;
    servers.remove(&name).await?;
    synchronize_server_caches(&windows, Some(&context), &server.id, None).await?;
    state.broadcast(Event::ServerInvalidated {
        server_id: server.id,
        server: name,
        next_name: None,
        endpoint_changed: true,
    });
    state.changed();
    Ok(())
}
async fn close_server_files(windows: &[Arc<WindowState>], name: &str) -> Result<()> {
    for context in windows {
        context.close_files(Some(name), None).await?;
        context
            .browsers
            .lock()
            .map_err(|_| unavailable())?
            .retain(|_, browser| {
                if browser.server() != name {
                    return true;
                }
                browser.close();
                false
            });
    }
    Ok(())
}

async fn synchronize_server_caches(
    windows: &[Arc<WindowState>],
    updated: Option<&Arc<WindowState>>,
    id: &str,
    next_name: Option<&str>,
) -> Result<()> {
    for context in windows {
        if updated.is_some_and(|updated| Arc::ptr_eq(updated, context)) {
            continue;
        }
        let servers = context.client.servers();
        if let Some(name) = next_name {
            servers.rename_cached(id, name).await;
        } else {
            servers.evict_cached(id).await?;
        }
    }
    Ok(())
}
#[tauri::command]
pub(crate) async fn server_config(
    window: WebviewWindow,
    state: State<'_, AppState>,
    name: String,
    updates: Option<Vec<(String, String)>>,
    revision: Option<i64>,
) -> Result<remote_codex_client::config::ConfigReport> {
    let context = state.window(&window)?;
    if let Some(updates) = updates {
        let report = context
            .client
            .config()
            .set_many_deferred(&name, &updates, revision.ok_or_else(unavailable)?)
            .await?;
        state.changed();
        return Ok(report);
    }
    Ok(context
        .client
        .config()
        .list_with_reconciliation(&name)
        .await?)
}
#[tauri::command]
pub(crate) async fn workspace_open(
    window: WebviewWindow,
    state: State<'_, AppState>,
    operation_id: String,
    server: String,
    path: String,
) -> Result<WorkspaceOpened> {
    let context = state.window(&window)?;
    if let Some((id, w)) = context
        .workspaces
        .lock()
        .map_err(|_| unavailable())?
        .iter()
        .find(|(_, w)| w.server() == server && w.path() == path)
    {
        return Ok(WorkspaceOpened {
            id: id.clone(),
            server: server.clone(),
            path: w.path().into(),
            hostname: w.files().hostname().map(str::to_owned),
        });
    }
    let workspace = operation(&context, operation_id, async {
        Ok(context.client.workspaces().open(&server, &path).await?)
    })
    .await?;
    let mut workspaces = context.workspaces.lock().map_err(|_| unavailable())?;
    if context.closing.load(std::sync::atomic::Ordering::Acquire) {
        workspace.close();
        return Err(unavailable());
    }
    let id = uuid::Uuid::new_v4().to_string();
    let result = WorkspaceOpened {
        id: id.clone(),
        path: workspace.path().into(),
        hostname: workspace.files().hostname().map(str::to_owned),
        server,
    };
    workspaces.insert(id.clone(), workspace);
    drop(workspaces);
    state.changed();
    Ok(result)
}
#[derive(Serialize)]
pub(crate) struct WorkspaceOpened {
    id: String,
    server: String,
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    hostname: Option<String>,
}
#[tauri::command]
pub(crate) async fn workspace_remove(
    window: WebviewWindow,
    state: State<'_, AppState>,
    server: String,
    path: String,
) -> Result<()> {
    let context = state.window(&window)?;
    context.close_files(Some(&server), Some(&path)).await?;
    context.client.workspaces().remove(&server, &path).await?;
    state.changed();
    Ok(())
}
#[tauri::command]
pub(crate) async fn workspace_close(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
) -> Result<()> {
    let context = state.window(&window)?;
    let workspace = context
        .workspaces
        .lock()
        .map_err(|_| unavailable())?
        .remove(&id);
    if let Some(workspace) = workspace {
        workspace.files().shutdown().await;
    }
    Ok(())
}
