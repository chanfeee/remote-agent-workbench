import type { HostCatalog, HostAction, HostResult } from './composerHost';
import type { GuardianDeniedAction } from './denials';
import type { Channel } from '@tauri-apps/api/core';
import type {
  Choice,
  CurrentWorkspace,
  FileContext,
  AttachmentInput,
  FileSearchPage,
  FileTailChunk,
  GitDiffPage,
  GitStatusReport,
  GitWorktreeResult,
  TextSearchPage,
  Granted,
  SkippedTransfers,
  Transfer,
  WorkspaceTarget,
} from './files';
import type {
  AppEvent,
  Catalog,
  ConfigReport,
  DirectoryPage,
  ExtensionCatalog,
  ExtensionRouteChange,
  ExtensionScope,
  ExtensionSelection,
  HistoryPage,
  Job,
  JobOutputPage,
  JobsPage,
  LocalExtensions,
  McpConfig,
  McpStatus,
  NativeStatus,
  Preferences,
  Server,
  Session,
  SessionDefaults,
  SessionOpened,
  SessionSnapshot,
  SessionSyncEntry,
  SessionSyncPullConflict,
  SyncedSessionManifest,
  TextFile,
  ToolOutputSource,
  TrustedIdentity,
  WindowTarget,
} from './types';

import type { AppPreferences, AppPreferencesPatch } from './preferences';
import type { ComposerCatalog, AccountUsage, SessionAction, Submission } from './session';
import type { RestartResult, UpdateMode, UpdateProgress, UpdateSnapshot } from './updates';

type Command<Args, Result = void> = { args: Args; result: Result };
type Operation = { operationId: string };
type Id = { id: string };
type FilePath = { context: string; path: string };
export type AuthenticationChange = { action: 'forget_password' };
export interface ServerAuthentication {
  password_saved: boolean;
}
type FileChange =
  { action: 'directory' | 'remove'; path: string } | { action: 'rename'; path: string; destination: string };
type NativeAction =
  Exclude<SessionAction, { action: 'steer' }> | (Extract<SessionAction, { action: 'steer' }> & { client_id: string });

// The private desktop IPC contract. Callers infer results from the command name.
export interface Commands {
  host_catalog: Command<{ sessionId: string | null; context: string | null }, HostCatalog>;
  host_action: Command<{ sessionId: string | null; context: string | null; request: HostAction }, HostResult>;
  session_memory: Command<{ id: string; enabled: boolean | null }, boolean>;
  session_denials: Command<Id, GuardianDeniedAction[]>;
  session_approve_denial: Command<Id & { reviewId: string }>;
  composer_feedback: Command<{ sessionId: string | null; reason: string; includeLogs: boolean }>;
  composer_prompts: Command<Record<string, never>, { name: string; description: string; hint: string; body: string }[]>;
  composer_catalog: Command<
    { sessionId: string | null; context: string | null; kind: 'skills' | 'mentions' },
    ComposerCatalog
  >;
  update_status: Command<Record<string, never>, UpdateSnapshot>;
  update_check: Command<Record<string, never>, UpdateSnapshot>;
  update_install: Command<{ channel: Channel<UpdateProgress> }, UpdateSnapshot>;
  update_configure: Command<{ mode: UpdateMode }, UpdateSnapshot>;
  restart_app: Command<{ force: boolean }, RestartResult>;
  attach: Command<{ channel: Channel<AppEvent> }, WindowTarget | null>;
  acknowledge: Command<Id>;
  session_stream_ready: Command<{ streamId: string; epoch: string; checkpointSeq: string }>;
  session_ack: Command<{ streamId: string; epoch: string; appliedThrough: string }>;
  session_stream_resync: Command<{ streamId: string; epoch: string; appliedThrough: string }>;
  catalog: Command<{ archived: boolean }, Catalog>;
  server_save: Command<
    Operation & {
      input: {
        name: string;
        address: string;
        port: number | null;
        settings: [string, string][];
      };
    },
    Server
  >;
  server_update: Command<{ name: string; nextName: string; address: string; port: number | null }, Server>;
  server_remove: Command<{ name: string }>;
  server_trust_identity: Command<Operation & { name: string }, TrustedIdentity>;
  server_config: Command<{ name: string; updates: [string, string][] | null; revision: number | null }, ConfigReport>;
  session_sync_list: Command<Operation & { server: string; workspace: string | null }, SessionSyncEntry[]>;
  session_sync_push: Command<Operation & { server: string; sessionId: string }, SyncedSessionManifest>;
  session_sync_pull: Command<
    Operation & { server: string; sessionId: string; conflict?: SessionSyncPullConflict; expectedRevision?: number },
    Session
  >;
  server_authentication: Command<
    Operation & { name: string; change: AuthenticationChange | null },
    ServerAuthentication
  >;
  workspace_open: Command<Operation & WorkspaceTarget, CurrentWorkspace>;
  workspace_remove: Command<WorkspaceTarget>;
  workspace_close: Command<Id>;
  directory_open: Command<Operation & { server: string }, string>;
  directory_browse: Command<Operation & { browser: string; path: string }, DirectoryPage>;
  directory_create: Command<Operation & { browser: string; parent: string; name: string }, string>;
  directory_close: Command<{ browser: string }>;
  file_context_open: Command<Operation & { server: string; path?: string }, FileContext>;
  file_context_close: Command<Id>;
  file_list: Command<FilePath, DirectoryPage>;
  file_read: Command<FilePath, TextFile>;
  file_read_tail: Command<FilePath & { maxBytes: number; endOffset: number | null }, FileTailChunk>;
  file_upload_attachment: Command<{ context: string; input: AttachmentInput }, string[]>;
  file_find: Command<
    { context: string; query: string; glob?: string; limit?: number; cursor?: string },
    FileSearchPage
  >;
  file_search: Command<
    { context: string; query: string; glob?: string; caseSensitive: boolean; maxMatches?: number; cursor?: string },
    TextSearchPage
  >;
  file_git_status: Command<{ context: string }, GitStatusReport>;
  file_git_diff: Command<
    { context: string; path?: string; staged: boolean; contextLines?: number; cursor?: number },
    GitDiffPage
  >;
  file_git_worktree_add: Command<
    Operation & { sessionId: string; browser: string; parent: string; name: string },
    GitWorktreeResult
  >;
  file_remove_tree: Command<FilePath & { expectedRevision?: string }, { removed: number }>;
  file_preview_read: Command<FilePath & Operation, ArrayBuffer | number[]>;
  file_write: Command<FilePath & { text: string; revision: string | null | undefined }, string>;
  file_change: Command<{ context: string; change: FileChange }>;
  project_mcp: Command<{ workspace: string; servers: McpConfig['servers'] | null; revision: string | null }, McpConfig>;
  local_extensions: Command<Record<string, never>, LocalExtensions>;
  save_local_extensions: Command<{ selection: ExtensionSelection }>;
  extension_catalog: Command<Operation & { server: string | null; workspace: string | null }, ExtensionCatalog>;
  save_extension_routes: Command<
    Operation & {
      scope: ExtensionScope;
      server: string | null;
      workspace: string | null;
      changes: ExtensionRouteChange[];
    }
  >;
  terminal_open: Command<
    Operation & {
      target: { kind: 'server'; server: string } | { kind: 'files'; context: string };
      columns: number;
      rows: number;
    },
    CurrentWorkspace
  >;
  terminal_input: Command<Id & { bytes: number[] }>;
  terminal_resize: Command<Id & { columns: number; rows: number }>;
  terminal_close: Command<Id>;
  native_status: Command<undefined, NativeStatus>;
  native_usage: Command<undefined, AccountUsage>;
  native_select: Command<{ path: string }, NativeStatus>;
  native_login: Command<{ cancelId: string | null }, { id: string; url: string } | null>;
  session_defaults: Command<{ server: string }, SessionDefaults>;
  session_open: Command<
    Operation & { input: WorkspaceTarget & { resume: string | null; takeover: boolean; mcp_source: string | null } },
    SessionOpened
  >;
  session_trust: Command<Operation & { preparation: string; accept: boolean }, SessionOpened | null>;
  session_action: Command<Id & { action: NativeAction }, Submission | null>;
  session_revert: Command<Id & { beforeTurnId: string }, { history: HistoryPage; snapshot: SessionSnapshot }>;
  session_side: Command<Id, Extract<SessionOpened, { status: 'open' }>>;
  session_fork: Command<Id, Extract<SessionOpened, { status: 'open' }>>;
  session_history: Command<Id & { cursor: string | null }, HistoryPage>;
  session_tool_output: Command<
    Id & { source: ToolOutputSource; offset: number },
    { text: string; next_offset: number | null }
  >;
  session_close: Command<Id>;
  session_metadata: Command<Id & { name: string | null; archived: boolean | null }>;
  session_mcp: Command<Id, McpStatus[]>;
  session_snapshot: Command<Id, SessionSnapshot>;
  session_status: Command<Id, SessionSnapshot>;
  transfer_pick: Command<{ folder: boolean }, Granted | null>;
  transfer_upload: Command<{ context: string; destination: string; token: string }, Transfer>;
  transfer_download: Command<{ context: string; source: string }, Transfer | null>;
  transfer_discard_grant: Command<{ token: string }>;
  transfer_remove: Command<{ ids: string[] }, string[]>;
  transfer_list: Command<undefined, Transfer[]>;
  transfer_run: Command<Id>;
  transfer_action: Command<
    Id & { action: { type: 'pause' | 'cancel' | 'restart' } | { type: 'resolve'; choice: Choice; all: boolean } }
  >;
  transfer_skipped: Command<Id & { after: number | null }, SkippedTransfers>;
  transfer_reveal: Command<Id>;
  jobs_list: Command<
    { server: string; thread?: string; state?: string; limit?: number; cursor?: string; cachedOnly?: boolean },
    JobsPage
  >;
  job_output: Command<Id & { server: string; after: number }, JobOutputPage>;
  job_cancel: Command<Id & { server: string }, Job>;
  preferences: Command<{ value: Preferences | null }, Preferences>;
  app_preferences: Command<{ patch: AppPreferencesPatch | null }, AppPreferences>;
  authentication_answer: Command<Id & { answer: string | null }>;
  cancel_operation: Command<Id>;
  new_window: Command<{ target: WindowTarget | null }, string>;
  editor_window_ready: Command<{ error: string | null }>;
  editor_window_cancel: Command<{ transfer: string }, boolean>;
  close_window: Command<{ cancel: boolean }>;
  external_link: Command<{ url: string }>;
}
