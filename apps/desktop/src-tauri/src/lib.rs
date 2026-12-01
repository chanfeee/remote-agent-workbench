mod authentication;
mod commands;
#[cfg(feature = "e2e")]
mod e2e;
mod error;
mod events;
mod menu;
mod opening;
mod session_streams;
mod state;
mod streams;
mod transfer_grants;
use tauri::Manager;

pub fn run() {
    #[cfg(feature = "e2e")]
    if let Err(error) = e2e::validate_environment() {
        eprintln!("RAW Test requires the isolated desktop E2E runner: {error:?}");
        std::process::exit(1);
    }
    let context = tauri::generate_context!();
    #[cfg(windows)]
    let context = {
        let mut context = context;
        context
            .config_mut()
            .plugins
            .0
            .entry("updater".into())
            .or_insert_with(|| serde_json::json!({
                "pubkey": include_str!("../../../../crates/client/src/updates/public.key").trim()
            }));
        context
    };
    #[cfg(feature = "e2e")]
    let context = {
        let mut context = context;
        // Native rendering assertions must also run when another app covers the test window.
        for window in &mut context.config_mut().app.windows {
            window.background_throttling =
                Some(tauri::utils::config::BackgroundThrottlingPolicy::Disabled);
        }
        context
    };
    let builder = tauri::Builder::default();
    #[cfg(feature = "e2e")]
    let builder = builder
        .plugin(tauri_plugin_wdio::init())
        .plugin(tauri_plugin_wdio_webdriver::init())
        .plugin(e2e::plugin());
    #[cfg(windows)]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    let application = builder
        .manage(state::AppState::default())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .setup(|app| {
            menu::install(app)?;
            #[cfg(not(feature = "e2e"))]
            commands::updates::start(app.handle().clone());
            Ok(())
        })
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.webview_windows().into_values().next() {
                let _ = window.set_focus();
            }
        }))
        .invoke_handler(tauri::generate_handler![
            commands::updates::update_status,
            commands::updates::update_check,
            commands::updates::update_install,
            commands::updates::update_configure,
            commands::restart::restart_app,
            commands::catalog::attach,
            commands::transfer_selection::transfer_pick,
            commands::transfer_selection::transfer_upload,
            commands::transfer_selection::transfer_download,
            commands::transfer_selection::transfer_discard_grant,
            commands::transfers::transfer_list,
            commands::transfers::transfer_remove,
            commands::transfers::transfer_run,
            commands::transfers::transfer_action,
            commands::transfers::transfer_skipped,
            commands::transfers::transfer_reveal,
            commands::jobs::jobs_list,
            commands::jobs::job_output,
            commands::jobs::job_cancel,
            commands::authentication::server_authentication,
            commands::catalog::catalog,
            commands::catalog::server_save,
            commands::catalog::server_update,
            commands::catalog::server_trust_identity,
            commands::catalog::server_remove,
            commands::catalog::server_config,
            commands::session_sync::session_sync_list,
            commands::session_sync::session_sync_push,
            commands::session_sync::session_sync_pull,
            commands::catalog::workspace_open,
            commands::catalog::workspace_remove,
            commands::catalog::workspace_close,
            commands::directories::directory_open,
            commands::directories::directory_browse,
            commands::directories::directory_close,
            commands::directories::directory_create,
            commands::file_contexts::file_context_open,
            commands::file_contexts::file_context_close,
            commands::files::file_list,
            commands::files::file_read,
            commands::files::file_read_tail,
            commands::files::file_upload_attachment,
            commands::files::file_find,
            commands::files::file_search,
            commands::files::file_git_status,
            commands::files::file_git_diff,
            commands::files::file_git_worktree_add,
            commands::files::file_remove_tree,
            commands::files::file_preview_read,
            commands::files::file_write,
            commands::files::file_change,
            commands::files::project_mcp,
            commands::terminals::terminal_open,
            commands::terminals::terminal_input,
            commands::terminals::terminal_resize,
            commands::terminals::terminal_close,
            commands::native::native_status,
            commands::native::local_extensions,
            commands::native::save_local_extensions,
            commands::session_controls::session_memory,
            commands::native::composer_feedback,
            commands::extensions::composer_prompts,
            commands::extensions::composer_catalog,
            commands::extensions::extension_catalog,
            commands::extensions::save_extension_routes,
            commands::native::native_usage,
            commands::native::session_defaults,
            commands::app_preferences::app_preferences,
            commands::native::native_login,
            commands::native::native_select,
            commands::session::session_open,
            commands::composer_host::host_catalog,
            commands::composer_host::host_action,
            commands::session::session_side,
            commands::session::session_fork,
            commands::window::session_stream_ready,
            commands::window::session_ack,
            commands::window::session_stream_resync,
            commands::session::session_trust,
            commands::denials::session_denials,
            commands::denials::session_approve_denial,
            commands::session_controls::session_action,
            commands::session_controls::session_history,
            commands::session_controls::session_tool_output,
            commands::session_controls::session_close,
            commands::session_controls::session_metadata,
            commands::session_controls::session_revert,
            commands::session_controls::session_mcp,
            commands::session_controls::session_snapshot,
            commands::session_controls::session_status,
            commands::window::preferences,
            commands::window::acknowledge,
            commands::window::authentication_answer,
            commands::window::cancel_operation,
            commands::editor_windows::editor_window_ready,
            commands::editor_windows::editor_window_cancel,
            commands::window::new_window,
            commands::window::close_window,
            commands::window::external_link
        ])
        .on_window_event(|window, event| {
            transfer_grants::dropped(window, event);
            if matches!(event, tauri::WindowEvent::Destroyed) {
                commands::window::destroyed(window.app_handle(), window.label());
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event
                && let Some(webview) = window.app_handle().get_webview_window(window.label())
                && commands::window::request_close(&webview)
            {
                api.prevent_close();
            }
        })
        .build(context);
    match application {
        Ok(app) => app.run(|app, event| {
            if let tauri::RunEvent::ExitRequested {
                api, code: None, ..
            } = event
            {
                let state = app.state::<state::AppState>();
                if let Ok(windows) = state.windows.lock()
                    && !windows.is_empty()
                {
                    api.prevent_exit();
                    for window in windows.values() {
                        window.send(state::Event::CloseRequested);
                    }
                }
            }
        }),
        Err(error) => {
            eprintln!("RAW could not start: {error}");
            std::process::exit(1);
        }
    }
}
