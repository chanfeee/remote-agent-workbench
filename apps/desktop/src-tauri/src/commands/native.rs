use crate::{
    error::Result,
    state::{AppState, Event, WindowState, unavailable},
};
use remote_codex_client::application::{
    ExtensionSelection, LocalExtensions, LoginStart, NativeHandle, NativeStatus,
};
use std::sync::atomic::Ordering;
use tauri::{Manager, State, WebviewWindow};

async fn open_native(window: &WebviewWindow, context: &WindowState) -> Result<NativeHandle> {
    let mut account = context.client.native().open().await?;
    let app = window.app_handle().clone();
    let label = window.label().to_owned();
    account.watch_account(move |shared_login| {
        let state = app.state::<AppState>();
        let Ok(windows) = state.windows.lock() else {
            return;
        };
        for (target, context) in windows.iter() {
            let peer = target != &label;
            if peer && shared_login {
                // A separate app server can still hold its previous auth in memory.
                context.native_stale.store(true, Ordering::Release);
            }
            if !peer || shared_login {
                context.send(Event::NativeAccountChanged);
            }
        }
    });
    Ok(account)
}

async fn native_account<'a>(
    window: &WebviewWindow,
    context: &'a WindowState,
) -> Result<tokio::sync::MutexGuard<'a, Option<NativeHandle>>> {
    let mut native = context.native.lock().await;
    if context.native_stale.swap(false, Ordering::AcqRel)
        && let Some(previous) = native.take()
    {
        previous.close().await;
    }
    if native.is_none() {
        *native = Some(open_native(window, context).await?);
    }
    Ok(native)
}

#[tauri::command]
pub(crate) async fn local_extensions(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<LocalExtensions> {
    Ok(state.window(&window)?.client.local_extensions().await?)
}

#[tauri::command]
pub(crate) async fn save_local_extensions(
    window: WebviewWindow,
    state: State<'_, AppState>,
    selection: ExtensionSelection,
) -> Result<()> {
    Ok(state
        .window(&window)?
        .client
        .save_local_extensions(&selection)?)
}

#[tauri::command]
pub(crate) async fn native_status(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<NativeStatus> {
    let context = state.window(&window)?;
    let native = native_account(&window, &context).await?;
    Ok(native
        .as_ref()
        .ok_or_else(crate::state::unavailable)?
        .status()
        .await?)
}
#[tauri::command]
pub(crate) async fn native_login(
    window: WebviewWindow,
    state: State<'_, AppState>,
    cancel_id: Option<String>,
) -> Result<Option<LoginStart>> {
    let context = state.window(&window)?;
    let native = native_account(&window, &context).await?;
    let account = native.as_ref().ok_or_else(crate::state::unavailable)?;
    if let Some(id) = cancel_id {
        account.cancel_login(&id).await?;
        Ok(None)
    } else {
        Ok(Some(account.login().await?))
    }
}
#[tauri::command]
pub(crate) async fn native_select(
    window: WebviewWindow,
    state: State<'_, AppState>,
    path: String,
) -> Result<NativeStatus> {
    let context = state.window(&window)?;
    let mut native = context.native.lock().await;
    context.client.select_program(path.clone().into()).await?;
    if let Some(previous) = native.take() {
        previous.close().await;
    }
    context.native_stale.store(false, Ordering::Release);
    let selected = open_native(&window, &context).await?;
    let status = selected.status().await?;
    *native = Some(selected);
    drop(native);
    let mut settings = super::window::load_preferences(&window)?;
    settings.codex_program = Some(path);
    super::window::preferences(window, state, Some(settings)).await?;
    Ok(status)
}

#[tauri::command]
pub(crate) async fn native_usage(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<remote_codex_client::application::AccountUsage> {
    let context = state.window(&window)?;
    let native = native_account(&window, &context).await?;
    Ok(native
        .as_ref()
        .ok_or_else(crate::state::unavailable)?
        .usage()
        .await?)
}
#[tauri::command]
pub(crate) async fn session_defaults(
    window: WebviewWindow,
    state: State<'_, AppState>,
    server: String,
) -> Result<remote_codex_client::application::SessionDefaults> {
    let context = state.window(&window)?;
    let native = context.native.lock().await;
    if context.closing.load(Ordering::Acquire) {
        return Err(unavailable());
    }
    let service = context.client.native();
    if let Some(account) = native.as_ref()
        && !context.native_stale.load(Ordering::Acquire)
    {
        return Ok(service.defaults(account, &server).await?);
    }
    // A preview needs configuration data but has no account interaction to keep alive.
    let preview = service.open().await?;
    let defaults = service.defaults(&preview, &server).await;
    preview.close().await;
    Ok(defaults?)
}

#[tauri::command]
pub(crate) async fn composer_feedback(
    window: WebviewWindow,
    state: State<'_, AppState>,
    session_id: Option<String>,
    reason: String,
    include_logs: bool,
) -> Result<()> {
    let owner = state.window(&window)?;
    let session = session_id
        .as_ref()
        .map(|id| owner.session(id))
        .transpose()?;
    let native = native_account(&window, &owner).await?;
    Ok(native
        .as_ref()
        .ok_or_else(crate::state::unavailable)?
        .feedback(
            &reason,
            include_logs,
            session.as_ref().and_then(|s| s.persisted_id()),
        )
        .await?)
}
