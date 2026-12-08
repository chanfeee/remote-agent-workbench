use crate::{
    error::{Error, Result},
    session_streams::{LiveSession, SessionCheckpoint},
    state::{AppState, WindowState, operation, owned_elsewhere, unavailable},
};
use remote_codex_client::application::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::{Manager, State, WebviewWindow};

#[derive(Deserialize)]
pub(crate) struct SessionInput {
    server: String,
    path: String,
    resume: Option<String>,
    takeover: bool,
    mcp_source: Option<String>,
}
#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum SessionOpened {
    Trust {
        preparation: String,
        server: String,
        path: String,
        names: Vec<String>,
        user_names: Vec<String>,
    },
    Open {
        session: Session,
        settings: Box<ConfirmedSettings>,
        models: Vec<ModelOption>,
        snapshot: Box<SessionSnapshot>,
        has_history: bool,
        #[serde(flatten)]
        checkpoint: SessionCheckpoint,
    },
}
#[tauri::command]
pub(crate) async fn session_open(
    window: WebviewWindow,
    state: State<'_, AppState>,
    operation_id: String,
    input: SessionInput,
) -> Result<SessionOpened> {
    let context = state.window(&window)?;
    let permit = match &input.resume {
        Some(id) => Some(state.openings.acquire(&window, id).await?),
        None => None,
    };
    state.changed();
    if let Some(id) = &input.resume {
        if owned_elsewhere(window.app_handle(), window.label(), id)?.is_some() {
            return Err(Error::new(
                "SESSION_FOCUSED",
                "This session is open in another window.",
            ));
        }
        if let Ok(live) = context.live_session(id) {
            return opened(&context, &live).await;
        }
    }
    let result = operation(&context, operation_id, async {
        let prepared = context
            .client
            .sessions()
            .prepare(OpenSession {
                server: input.server,
                path: input.path,
                resume: input.resume,
                takeover: input.takeover,
                mcp_source: input.mcp_source,
            })
            .await?;
        prepared.save_mcp_conflict_choices().await?;
        let trust = prepared.trust();
        if trust.required {
            let id = uuid::Uuid::new_v4().to_string();
            let mut pending = context.prepared.lock().map_err(|_| unavailable())?;
            if pending.len() >= 16 {
                return Err(Error::new(
                    "OPERATION_BUSY",
                    "Resolve pending project trust prompts first.",
                ));
            }
            pending.insert(
                id.clone(),
                crate::opening::PreparedOpen {
                    session: prepared,
                    _permit: permit,
                },
            );
            return Ok(SessionOpened::Trust {
                preparation: id,
                server: trust.server,
                path: trust.path,
                names: trust.names,
                user_names: trust.user_names,
            });
        }
        register(
            &context,
            prepared.open(false).await?,
            window.app_handle().clone(),
        )
        .await
    })
    .await;
    state.changed();
    result
}
#[tauri::command]
pub(crate) async fn session_trust(
    window: WebviewWindow,
    state: State<'_, AppState>,
    operation_id: String,
    preparation: String,
    accept: bool,
) -> Result<Option<SessionOpened>> {
    let context = state.window(&window)?;
    let prepared = context
        .prepared
        .lock()
        .map_err(|_| unavailable())?
        .remove(&preparation)
        .ok_or_else(unavailable)?;
    if !accept {
        drop(prepared);
        state.changed();
        return Ok(None);
    }
    let result = operation(&context, operation_id, async {
        Ok(Some(
            register(
                &context,
                prepared.session.open(true).await?,
                window.app_handle().clone(),
            )
            .await?,
        ))
    })
    .await;
    drop(prepared._permit);
    state.changed();
    result
}
#[tauri::command]
pub(crate) async fn session_side(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
) -> Result<SessionOpened> {
    let context = state.window(&window)?;
    let handle = Box::pin(context.session(&id)?.side()).await?;
    register(&context, handle, window.app_handle().clone()).await
}

#[tauri::command]
pub(crate) async fn session_fork(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
) -> Result<SessionOpened> {
    let context = state.window(&window)?;
    let handle = Box::pin(context.session(&id)?.fork()).await?;
    let result = register(&context, handle, window.app_handle().clone()).await;
    state.changed();
    result
}

async fn opened(context: &WindowState, live: &LiveSession) -> Result<SessionOpened> {
    let models = live.models().await?;
    let (checkpoint, snapshot) = context.session_opening(live)?;
    Ok(SessionOpened::Open {
        session: live.session().clone(),
        settings: Box::new(snapshot.settings.clone()),
        models,
        snapshot: Box::new(snapshot),
        has_history: live.persisted_id().is_some(),
        checkpoint,
    })
}

async fn register(
    context: &Arc<WindowState>,
    handle: SessionHandle,
    app: tauri::AppHandle,
) -> Result<SessionOpened> {
    let result = match context.install_session(handle.clone(), app.clone()) {
        Ok(live) => match opened(context, &live).await {
            Ok(result) => return Ok(result),
            Err(error) => {
                let removed = context.remove_live_session(&live);
                let retired = context.retire_session_stream(&live.stream_id);
                removed.and(retired).err().unwrap_or(error)
            }
        },
        Err(error) => error,
    };
    handle.close().await;
    Err(result)
}
