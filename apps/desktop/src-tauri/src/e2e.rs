use crate::{
    error::{Error, Result},
    state::AppState,
};
use std::path::PathBuf;
use tauri::{Emitter, EventTarget, State, WebviewWindow};

fn run_dir() -> Result<PathBuf> {
    std::env::var_os("REMOTE_CODEX_E2E_RUN")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_dir())
        .ok_or_else(|| Error::new("E2E_ENVIRONMENT", "The test run directory is missing."))
}

pub(crate) fn validate_environment() -> Result<()> {
    let run = run_dir()?;
    let root = std::env::var_os("REMOTE_CODEX_E2E_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| run.clone());
    for (variable, expected) in [
        ("REMOTE_CODEX_DATA_DIR", root.join("state")),
        ("REMOTE_CODEX_DESKTOP_STATE_DIR", root.join("preferences")),
        ("CODEX_HOME", root.join("codex")),
        ("REMOTE_CODEX_SSH_HOME", run.join("ssh-profile")),
    ] {
        if std::env::var_os(variable).as_deref() != Some(expected.as_os_str()) {
            return Err(Error::new(
                "E2E_ENVIRONMENT",
                "The isolated test profile is missing.",
            ));
        }
    }
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum DragPhase {
    Enter,
    Leave,
    Drop,
}

#[tauri::command]
fn drop_file(window: WebviewWindow, name: String, x: f64, y: f64, phase: DragPhase) -> Result<()> {
    let directory = run_dir()?.join("drop-source").canonicalize()?;
    let path = directory.join(name).canonicalize()?;
    if !path.starts_with(&directory) || !path.is_file() || !x.is_finite() || !y.is_finite() {
        return Err(Error::new("E2E_DROP", "Invalid desktop drop fixture."));
    }
    let target = EventTarget::labeled(window.label());
    let position = tauri::PhysicalPosition::new(x, y);
    match phase {
        DragPhase::Enter => window.emit_to(
            target,
            "tauri://drag-enter",
            serde_json::json!({ "position": position, "paths": [path] }),
        )?,
        DragPhase::Leave => window.emit_to(target, "tauri://drag-leave", ())?,
        DragPhase::Drop => crate::transfer_grants::dropped(
            &window.as_ref().window(),
            &tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop {
                paths: vec![path],
                position,
            }),
        ),
    }
    Ok(())
}

#[tauri::command]
async fn register_ssh(
    window: WebviewWindow,
    state: State<'_, AppState>,
    port: u16,
    name: Option<String>,
    identity: Option<String>,
) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let codex = std::env::var_os("REMOTE_CODEX_E2E_CODEX").map(PathBuf::from);
        let identity = identity.map(PathBuf::from);
        state
            .window(&window)?
            .client
            .register_desktop_fixture(
                &run_dir()?,
                port,
                codex.as_deref(),
                name.as_deref(),
                identity.as_deref(),
            )
            .await?;
        state.changed();
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, state, port, name, identity);
        Err(Error::new(
            "E2E_SSH",
            "The loopback SSH fixture requires macOS.",
        ))
    }
}

pub(crate) fn plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("desktop-fixtures")
        .invoke_handler(tauri::generate_handler![drop_file, register_ssh])
        .build()
}
