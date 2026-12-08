pub(crate) mod app_preferences;
pub(crate) mod authentication;
pub(crate) mod catalog;
pub(crate) mod composer_host;
pub(crate) mod denials;
pub(crate) mod directories;
pub(crate) mod extensions;
pub(crate) mod file_contexts;
pub(crate) mod files;
pub(crate) mod jobs;
pub(crate) mod native;
pub(crate) mod restart;
pub(crate) mod session;
pub(crate) mod session_controls;
pub(crate) mod session_sync;
pub(crate) mod terminals;
pub(crate) mod transfer_selection;
pub(crate) mod transfers;
pub(crate) mod updates;
pub(crate) mod window;

pub(crate) mod editor_windows;

#[cfg(windows)]
pub(crate) mod windows_updates;

#[cfg(test)]
mod tests {
    use super::{catalog, session};
    use crate::state::{AppState, WindowState, operation};
    use std::{future::Future, mem::size_of, sync::Arc};
    use tauri::{State, WebviewWindow};

    fn assert_small<F: Future>(name: &str) {
        let bytes = size_of::<F>();
        assert!(bytes <= 16 * 1024, "{name} future is {bytes} bytes");
    }

    // Infer the command future's type without creating a WebView.
    fn assert_command<Args, F: Future>(
        name: &str,
        _command: impl FnOnce(WebviewWindow, State<'static, AppState>, Args) -> F,
    ) {
        assert_small::<F>(name);
    }

    #[test]
    fn connection_command_futures_stay_small() {
        assert_command("attach", catalog::attach);
        assert_command("server_save", |window, state, (id, input)| {
            catalog::server_save(window, state, id, input)
        });
        assert_command("server_trust_identity", |window, state, (id, name)| {
            catalog::server_trust_identity(window, state, id, name)
        });
        assert_command("workspace_open", |window, state, (id, server, path)| {
            catalog::workspace_open(window, state, id, server, path)
        });
        assert_command("session_open", |window, state, (id, input)| {
            session::session_open(window, state, id, input)
        });
        assert_command(
            "session_trust",
            |window, state, (id, preparation, accept)| {
                session::session_trust(window, state, id, preparation, accept)
            },
        );
        assert_command("session_side", session::session_side);
        assert_command("session_fork", session::session_fork);
    }

    #[test]
    fn operation_future_does_not_store_its_body_inline() {
        fn check<F: Future>(_operation: impl FnOnce(&'static Arc<WindowState>) -> F) {
            assert_small::<F>("operation");
        }
        check(|context| {
            operation(
                context,
                String::new(),
                std::future::ready(Ok([0_u8; 32 * 1024])),
            )
        });
    }
}
