//! Application boundary shared by the CLI and desktop clients.
mod authentication;
pub(crate) mod composer;
pub mod composer_host;
pub(crate) mod composer_roles;
mod config;
mod configuration_sync;
pub(crate) mod connections;
mod directory;
#[cfg(all(feature = "desktop-e2e", target_os = "macos"))]
mod e2e;
mod extensions;
mod files;
mod handle;
mod jobs;
mod local_extensions;
mod prompts;
pub use prompts::CustomPrompt;
pub use remote_codex_core::composer::{
    CatalogKind, ComposerCatalog, ComposerReference, ReferenceKind,
};
mod native;
mod notice;
mod output;
mod project_mcp;
mod server;
mod session;
mod session_sync;
mod shell;
mod terminal;
mod transfer_creation;
mod transfers;
mod workspace;
pub use crate::extensions::routing::{
    ExtensionRouteChange, ExtensionRules, ExtensionScope, McpRoute, ScopedExtensionRules,
    SkillRoute,
};
pub use crate::ssh::interaction::{
    AuthenticationHandler, AuthenticationKind, AuthenticationPrompt,
};
pub use crate::updates::{
    UPDATE_CHECK_INTERVAL, UpdateComponent, UpdateMode, UpdateProgress, UpdateRelease,
    UpdateSnapshot, Updater,
};
pub use authentication::ServerAuthentication;
pub use directory::DirectoryBrowser;
pub use extensions::{ExtensionCatalog, ExtensionEntry, ExtensionSource};
pub use files::{
    FileHandle, FileSearchPage, FileServerBinding, FileTailChunk, GitDiffPage, GitStatusReport,
    GitWorktreeResult, MAX_ATTACHMENT_BYTES, RemoveTreeResult, TextSearchPage,
    validate_attachment_image, validate_attachment_image_header,
};
pub use native::{LoginStart, NativeHandle, NativeService, NativeStatus};
pub use project_mcp::{ProjectMcpConfig, ProjectMcpServer};
pub use remote_codex_core::desktop::*;
pub use remote_codex_core::goals::*;
pub use remote_codex_core::status::{AccountUsage, Submission};
pub use remote_codex_protocol::{DirectoryPage, TextFile};
pub use shell::{ShellEvent, ShellHandle};
pub use transfers::{
    Choice as TransferChoice, Conflict as TransferConflict, Direction as TransferDirection,
    Progress as TransferProgress, SkippedTransfers, Status as TransferStatus, Transfer,
    TransferService,
};
pub use workspace::{Workspace, WorkspaceHandle, WorkspaceService};

pub use crate::credentials::validate_password as validate_ssh_password;
pub use crate::servers::status::ServerStatus;
pub use config::ConfigService;
pub use handle::{SessionHandle, TerminalAttachment};
pub use jobs::{Job, JobOutputChunk, JobOutputPage, JobOutputRecord, JobsPage};
pub use local_extensions::{ExtensionSelection, LocalExtensions};
pub use notice::{ClientNotice, ConfigurationSyncStatus, NoticeHandler};
pub use remote_codex_core::session::{
    ApprovalDecision, CachedSession, HistoryPage, ReviewTarget, Session, SessionEvent,
    SessionSettings,
};
pub use server::{AddServer, ServerList, ServerService, ServerSummary, TrustedIdentity};
pub use session::{OpenSession, PreparedSession, ProjectTrust, SessionService};
pub use session_sync::{
    SessionSyncEntry, SessionSyncService, SessionSyncState, SyncPullConflict, SyncedSessionManifest,
};

use crate::{Result, progress::PrepareEvent, store::LocalStore};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
};

#[derive(Clone, Default)]
pub struct ServiceBundle {
    image: ServiceImage,
    pub sha256: String,
}

#[derive(Clone)]
enum ServiceImage {
    Embedded(&'static [u8]),
    Owned(Arc<[u8]>),
}

impl Default for ServiceImage {
    fn default() -> Self {
        Self::Embedded(&[])
    }
}

impl ServiceBundle {
    /// Borrow an executable included in the application at build time.
    pub fn embedded(bytes: &'static [u8], sha256: String) -> Self {
        Self {
            image: ServiceImage::Embedded(bytes),
            sha256,
        }
    }

    /// Share an executable supplied at runtime.
    pub fn owned(bytes: Arc<[u8]>, sha256: String) -> Self {
        Self {
            image: ServiceImage::Owned(bytes),
            sha256,
        }
    }

    pub fn bytes(&self) -> &[u8] {
        match &self.image {
            ServiceImage::Embedded(bytes) => bytes,
            ServiceImage::Owned(bytes) => bytes,
        }
    }
}

pub type Progress = Arc<dyn Fn(PrepareEvent) + Send + Sync>;

#[derive(Clone, Default)]
pub struct ClientOptions {
    pub codex_program: Option<PathBuf>,
    pub desktop_discovery: bool,
    pub local_extensions: Option<PathBuf>,
    pub authentication: Option<AuthenticationHandler>,
    pub data_dir: Option<PathBuf>,
    pub ssh_config: Option<PathBuf>,
    pub disable_saved_ssh_passwords: bool,
    pub interactive: bool,
    pub service: ServiceBundle,
    pub progress: Option<Progress>,
    pub notice: Option<NoticeHandler>,
}

#[derive(Clone)]
pub struct Client(Arc<State>);

struct State {
    selected_program: Mutex<Option<PathBuf>>,
    store: LocalStore,
    directory: PathBuf,
    options: ClientOptions,
    sessions: Mutex<Owners>,
    connections: connections::ConnectionPool,
    shutdown: tokio::sync::OnceCell<()>,
    transfers: Arc<crate::transfers::runtime::Runtime>,
    cleanup_warned: std::sync::atomic::AtomicBool,
}

#[derive(Default)]
struct Owners {
    closed: bool,
    sessions: Vec<Weak<crate::local::LocalRuntime>>,
}

impl Client {
    pub async fn open(options: ClientOptions) -> Result<Self> {
        let directory = options
            .data_dir
            .clone()
            .map(Ok)
            .unwrap_or_else(crate::store::default_data_dir)?;
        let store = LocalStore::open(&directory).await?;
        let client = Self(Arc::new(State {
            selected_program: Mutex::new(options.codex_program.clone()),
            store,
            directory,
            options,
            sessions: Mutex::new(Owners::default()),
            connections: connections::ConnectionPool::default(),
            shutdown: tokio::sync::OnceCell::new(),
            transfers: Arc::default(),
            cleanup_warned: std::sync::atomic::AtomicBool::new(false),
        }));
        Ok(client)
    }

    pub fn servers(&self) -> ServerService {
        ServerService {
            client: self.clone(),
        }
    }
    pub fn config(&self) -> ConfigService {
        ConfigService {
            client: self.clone(),
        }
    }
    pub fn sessions(&self) -> SessionService {
        SessionService {
            client: self.clone(),
        }
    }
    pub fn session_sync(&self) -> SessionSyncService {
        SessionSyncService {
            client: self.clone(),
        }
    }
    pub fn workspaces(&self) -> WorkspaceService {
        WorkspaceService {
            client: self.clone(),
        }
    }
    pub fn transfers(&self) -> TransferService {
        TransferService {
            client: self.clone(),
        }
    }
    pub fn native(&self) -> NativeService {
        NativeService {
            client: self.clone(),
        }
    }
    pub async fn select_program(&self, path: PathBuf) -> Result<()> {
        let program = self.0.resolve_program(Some(path)).await?;
        *self
            .0
            .selected_program
            .lock()
            .map_err(|_| crate::ClientError::RemoteResponse)? = Some(program.path);
        Ok(())
    }
    pub async fn close(&self) {
        self.0
            .shutdown
            .get_or_init(|| async {
                let sessions = self
                    .0
                    .sessions
                    .lock()
                    .map(|mut owners| {
                        owners.closed = true;
                        std::mem::take(&mut owners.sessions)
                    })
                    .unwrap_or_default();
                for session in sessions {
                    if let Some(session) = session.upgrade() {
                        session.shutdown().await;
                    }
                }
                self.0.transfers.close().await;
                self.0.close_connections().await;
                self.0.store.close().await;
            })
            .await;
    }
}

impl State {
    async fn program(&self) -> Result<remote_codex_adapter::program::Launch> {
        let mut program = self.base_program().await?;
        if let Some(path) = &self.options.local_extensions {
            local_extensions::apply(path, &mut program)?;
        }
        Ok(program)
    }

    async fn base_program(&self) -> Result<remote_codex_adapter::program::Launch> {
        let selected = self
            .selected_program
            .lock()
            .map_err(|_| crate::ClientError::RemoteResponse)?
            .clone();
        self.resolve_program(selected).await
    }

    async fn resolve_program(
        &self,
        selected: Option<PathBuf>,
    ) -> Result<remote_codex_adapter::program::Launch> {
        Ok(if self.options.desktop_discovery {
            remote_codex_adapter::program::discover_desktop(selected).await?
        } else if let Some(path) = selected {
            remote_codex_adapter::program::validate(remote_codex_adapter::program::Launch::new(
                path,
            ))
            .await?
        } else {
            remote_codex_adapter::program::discover().await?
        })
    }
    fn ensure_open(&self) -> Result<()> {
        if self.sessions.lock().is_ok_and(|owners| !owners.closed) {
            Ok(())
        } else {
            Err(crate::ClientError::Argument("application client is closed"))
        }
    }

    fn register(&self, runtime: &Arc<crate::local::LocalRuntime>) -> Result<()> {
        let mut owners = self
            .sessions
            .lock()
            .map_err(|_| crate::ClientError::RemoteResponse)?;
        if owners.closed {
            return Err(crate::ClientError::Argument("application client is closed"));
        }
        owners.sessions.retain(|session| session.strong_count() > 0);
        owners.sessions.push(Arc::downgrade(runtime));
        Ok(())
    }

    fn progress(&self, event: PrepareEvent) {
        if let Some(callback) = crate::progress::current().or_else(|| self.options.progress.clone())
        {
            callback(event);
        }
    }

    fn bundle(&self) -> crate::servers::ServerBundle<'_> {
        crate::servers::ServerBundle {
            bytes: self.options.service.bytes(),
            sha256: &self.options.service.sha256,
        }
    }

    pub(super) fn bundle_for(
        &self,
        _server: &crate::store::ConnectionRecord,
    ) -> crate::servers::ServerBundle<'_> {
        #[cfg(all(feature = "desktop-e2e", target_os = "macos"))]
        if let Some(fixture) = e2e::fixture_bundle_for(&self.directory, _server) {
            return crate::servers::ServerBundle {
                bytes: fixture.bytes(),
                sha256: &fixture.sha256,
            };
        }
        self.bundle()
    }
}

#[cfg(test)]
fn assert_small_future<Args, F: std::future::Future>(
    name: &str,
    _entrypoint: impl FnOnce(Args) -> F,
) {
    // Infer the future type without invoking the entry point.
    let bytes = std::mem::size_of::<F>();
    assert!(bytes <= 16 * 1024, "{name} future is {bytes} bytes");
}

#[cfg(test)]
mod service_bundle_tests {
    use super::*;

    #[test]
    fn embedded_bundles_reuse_the_static_image() {
        static IMAGE: &[u8] = b"embedded service image";
        let first = ServiceBundle::embedded(IMAGE, "build".into());
        let second = ServiceBundle::embedded(IMAGE, "build".into());
        assert!(std::ptr::eq(first.bytes(), IMAGE));
        assert!(std::ptr::eq(second.bytes(), IMAGE));
        assert!(std::ptr::eq(first.clone().bytes(), IMAGE));
    }

    #[test]
    fn owned_bundles_share_a_runtime_image_with_its_trailer() -> std::io::Result<()> {
        let fixture = tempfile::NamedTempFile::new()?;
        std::fs::write(fixture.path(), b"service from a caller-selected file")?;
        let mut bytes = std::fs::read(fixture.path())?;
        bytes.extend_from_slice(b"\ncompatible build trailer\n");
        let image: Arc<[u8]> = bytes.into();
        let first = ServiceBundle::owned(image.clone(), "modified build".into());
        let second = first.clone();
        assert!(std::ptr::eq(second.bytes(), &*image));
        drop(first);
        drop(image);
        assert_eq!(
            second.bytes(),
            b"service from a caller-selected file\ncompatible build trailer\n"
        );
        Ok(())
    }
}
