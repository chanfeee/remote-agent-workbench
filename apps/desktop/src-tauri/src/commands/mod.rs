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
