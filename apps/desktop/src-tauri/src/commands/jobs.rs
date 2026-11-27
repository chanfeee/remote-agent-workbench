use crate::{
    error::Result,
    state::{AppState, unavailable},
};
use remote_codex_client::application::{Job, JobOutputPage, JobsPage};
use tauri::{Manager, State, WebviewWindow};

#[tauri::command]
pub(crate) async fn jobs_list(
    window: WebviewWindow,
    server: String,
    thread: Option<String>,
    state: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
    cached_only: Option<bool>,
) -> Result<JobsPage> {
    let app = window.try_state::<AppState>().ok_or_else(unavailable)?;
    let context = app.window(&window)?;
    Ok(context
        .client
        .servers()
        .jobs(
            &server,
            thread.as_deref(),
            state.as_deref(),
            limit,
            cursor.as_deref(),
            cached_only.unwrap_or_default(),
        )
        .await?)
}

#[tauri::command]
pub(crate) async fn job_output(
    window: WebviewWindow,
    app: State<'_, AppState>,
    server: String,
    id: String,
    after: i64,
) -> Result<JobOutputPage> {
    let context = app.window(&window)?;
    Ok(context
        .client
        .servers()
        .job_output(&server, &id, after)
        .await?)
}

#[tauri::command]
pub(crate) async fn job_cancel(
    window: WebviewWindow,
    app: State<'_, AppState>,
    server: String,
    id: String,
) -> Result<Job> {
    let context = app.window(&window)?;
    Ok(context.client.servers().cancel_job(&server, &id).await?)
}
