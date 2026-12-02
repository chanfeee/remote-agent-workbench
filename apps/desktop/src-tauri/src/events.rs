use remote_codex_client::application::*;
use serde::Serialize;

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Event {
    TransfersRemoved {
        ids: Vec<String>,
    },
    FileRelocated {
        server: String,
        source: String,
        destination: String,
        context: String,
    },
    Transfer {
        transfer: Transfer,
    },
    FilesDropped {
        token: String,
        names: Vec<String>,
        x: f64,
        y: f64,
    },
    AppPreferencesChanged {
        preferences: crate::commands::app_preferences::AppPreferences,
    },
    FocusSession {
        id: String,
    },
    UiAction {
        action: String,
    },
    Delivery {
        id: String,
        event: Box<Event>,
    },
    AuthenticationEnded {
        id: String,
    },
    SessionBatch {
        stream_id: String,
        session_id: String,
        epoch: String,
        first_seq: String,
        last_seq: String,
        entries: Vec<SessionEvent>,
    },
    SessionCheckpoint {
        stream_id: String,
        session_id: String,
        epoch: String,
        through_seq: String,
        snapshot: Box<SessionSnapshot>,
        pending_controls: Vec<SessionEvent>,
    },
    Terminal {
        id: String,
        event: ShellEvent,
    },
    Progress {
        operation: String,
        event: remote_codex_client::progress::PrepareEvent,
    },
    Authentication {
        id: String,
        prompt: AuthenticationPrompt,
    },
    Notice {
        message: String,
    },
    ConfigurationSync {
        server_id: String,
        server: String,
        revision: i64,
        status: ConfigurationSyncStatus,
        message: String,
    },
    CatalogChanged,
    NativeAccountChanged,
    ServerInvalidated {
        server_id: String,
        server: String,
        next_name: Option<String>,
        endpoint_changed: bool,
    },
    UpdatesChanged,
    OperationFinished {
        id: String,
    },
    CloseRequested,
}
