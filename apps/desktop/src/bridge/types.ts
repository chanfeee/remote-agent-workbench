import type { RateLimit, SessionStatus, TokenUsage, TurnState, TurnTiming } from './session';
export interface Failure {
  code: string;
  message: string;
  outcome_unknown?: boolean;
}
export interface Job {
  id: string;
  process_id: string;
  kind: string;
  channel: string;
  thread: string | null;
  cwd: string;
  state: string;
  exit_code: number | null;
  created_at: number;
  updated_at: number;
  output_truncated: boolean;
}
export interface JobsPage {
  jobs: Job[];
  next_cursor: string | null;
}
export interface JobOutputRecord {
  processId: string;
  seq: number;
  stream: string;
  chunk: string;
}
export interface JobOutputPage {
  job: Job;
  chunks: JobOutputRecord[];
  next_cursor: number;
}
export interface Server {
  id: string;
  name: string;
  endpoint: { host: string; user: string | null; port: number | null };
}
export interface TrustedIdentity {
  server: string;
  identity: string;
  rebound_sessions: number;
}
export interface Workspace {
  server_id: string;
  server: string;
  path: string;
  used_at: number;
}
export interface Session {
  id: string;
  title: string;
  cwd: string;
  created_at: number;
  updated_at: number;
  archived: boolean;
  state: string;
}
export interface CachedSession {
  server_id: string;
  server: string;
  session: Session;
}
export interface SyncedSessionManifest {
  session_id: string;
  title: string;
  cwd: string;
  created_at: number;
  updated_at: number;
  archived: boolean;
  execution_mode: string;
  codex_version: string;
  revision: number;
  rollout_sha256: string;
  rollout_bytes: number;
  source_installation: string;
  synced_at: number;
}
export interface SessionSyncEntry {
  session_id: string;
  local: Session | null;
  manifest: SyncedSessionManifest | null;
  state: 'local_only' | 'synced' | 'remote_newer' | 'not_imported' | 'diverged';
}
export type SessionSyncPullConflict = 'reject' | 'keep_local_backup' | 'replace';
export interface Settings {
  mode: 'agent' | 'plan';
  model: string;
  effort: string | null;
  service_tier?: string | null;
  summary?: string | null;
  plan_effort?: string | null;
  full_access: boolean;
  approval_policy: string;
  reviewer: string;
}
export interface Model {
  id: string;
  name: string;
  description: string;
  efforts: string[];
  default_effort: string;
  service_tiers?: ServiceTier[];
  default_service_tier?: string | null;
}
export interface ServiceTier {
  id: string;
  name: string;
  description: string;
}
export interface SessionDefaults {
  settings: Settings;
  models: Model[];
}
interface LiveSession {
  session: Session;
  server: string;
  settings: Settings;
}
export type WindowTarget =
  | import('./editor').ContentTarget
  | { kind: 'server'; server: string }
  | { kind: 'workspace'; server: string; path: string }
  | { kind: 'session'; id: string };
export interface Catalog {
  open_session_ids: string[];
  servers: Server[];
  workspaces: Workspace[];
  sessions: CachedSession[];
  live: LiveSession[];
}
export interface Entry {
  name: string;
  path: string;
  directory: boolean;
  symlink: boolean;
  size: number;
}
export interface DirectoryPage {
  entries: Entry[];
  truncated: boolean;
}
export interface TextFile {
  path: string;
  text: string;
  revision: string;
}
export interface ToolItem {
  id: string;
  kind: string;
  title: string;
  read_files?: { name: string; path: string }[];
  output: string;
  output_source?: ToolOutputSource;
  status: string;
  changes: { path: string; diff: string }[];
  input?: string;
  links?: { title: string; url: string; description?: string }[];
}
export interface ToolOutputSource {
  session: string;
  turn: string;
  cursor: string | null;
  item: string;
}
interface InputField {
  id: string;
  label: string;
  description: string;
  kind: string;
  required: boolean;
  choices: string[];
  secret: boolean;
}
export interface PermissionRequest {
  kind: 'permissions';
  reason: string | null;
  cwd: string | null;
  environment: string | null;
  filesystem: {
    access: 'read' | 'write' | 'deny' | 'unrecognized';
    kind: 'path' | 'glob' | 'special' | 'unrecognized';
    target: string | null;
  }[];
  filesystem_omitted: number;
  glob_scan_max_depth: string | null;
  network: 'absent' | 'unspecified' | 'enabled' | 'disabled' | 'unrecognized';
  network_scope_unrecognized: boolean;
  unrecognized: boolean;
}
export type Interaction =
  | { kind: 'questions'; fields: InputField[] }
  | { kind: 'mcp_form'; fields: InputField[]; server: string; message: string }
  | { kind: 'mcp_url'; server: string; message: string; url: string }
  | PermissionRequest
  | { kind: 'unsupported'; message: string };
export type Environment =
  | { status: 'ready' | 'closed' | 'disconnected' }
  | { status: 'reconnecting'; attempt: number; max_attempts: number; retry_in_ms: number }
  | { status: 'recovering'; reason: string }
  | { status: 'action_required'; code: string; message: string };
export interface Goal {
  thread_id: string;
  objective: string;
  status: 'active' | 'paused' | 'blocked' | 'usage_limited' | 'budget_limited' | 'complete';
  token_budget: number | null;
  tokens_used: number;
  time_used_seconds: number;
}
export interface Plan {
  turn: string;
  explanation: string | null;
  steps: { step: string; status: string }[];
}
export interface AsyncQuestion {
  title: string;
  options: string[];
}
export type SessionEvent =
  | { type: 'session_updated'; session: Session }
  | { type: 'activity_changed'; activity: string; active_flags: string[] }
  | { type: 'usage_changed'; usage: TokenUsage }
  | { type: 'rate_limits_changed'; limits: RateLimit[] }
  | { type: 'user_message'; item_id: string; client_id: string | null; turn_id: string; text: string }
  | { type: 'goal_changed'; goal: Goal | null }
  | { type: 'plan_changed'; plan: Plan }
  | { type: 'plan_message'; item_id: string; turn_id: string; text: string; complete: boolean }
  | {
      type: 'message';
      item_id: string;
      turn_id: string;
      phase: string | null;
      text: string;
      complete: boolean;
      delivery?: string | null;
      questions?: AsyncQuestion[];
    }
  | { type: 'tool_output'; item_id: string; turn_id: string; text: string }
  | { type: 'mcp_tool_progress'; thread_id: string; turn_id: string; item_id: string; message: string }
  | { type: 'tool_changed'; item: ToolItem; turn_id: string }
  | {
      type: 'approval_requested';
      request_id: string;
      description: string;
      thread_id?: string | null;
      subagent?: boolean;
    }
  | {
      type: 'interaction_requested';
      request_id: string;
      interaction: Interaction;
      thread_id?: string | null;
      subagent?: boolean;
    }
  | { type: 'interaction_required'; request_id: string; kind: string }
  | { type: 'interaction_resolved'; request_id: string }
  | { type: 'turn_started'; id: string; timing: TurnTiming }
  | { type: 'turn_completed'; id: string; timing: TurnTiming; outcome: { status: string; message?: string } }
  | { type: 'settings_changed'; settings: Settings }
  | { type: 'environment_changed'; state: Environment }
  | { type: 'warning'; message: string }
  | { type: 'closed'; reason: string | null };
export interface AuthPrompt {
  target: string;
  kind: 'host_key' | 'password' | 'passphrase' | 'challenge';
  message: string;
}
export type ShellEvent = { type: 'output'; bytes: number[] } | { type: 'closed'; code: number | null };
export type Progress =
  | { type: 'stage'; data: string }
  | { type: 'transfer'; data: { kind: string; transferred_bytes: number; total_bytes: number | null } };
export type AppEvent =
  | { kind: 'transfers_removed'; ids: string[] }
  | { kind: 'file_relocated'; server: string; source: string; destination: string; context: string }
  | { kind: 'transfer'; transfer: import('./files').Transfer }
  | { kind: 'files_dropped'; token: string; names: string[]; x: number; y: number }
  | { kind: 'app_preferences_changed'; preferences: import('./preferences').AppPreferences }
  | { kind: 'focus_session'; id: string }
  | { kind: 'ui_action'; action: string }
  | { kind: 'delivery'; id: string; event: AppEvent }
  | { kind: 'authentication_ended'; id: string }
  | { kind: 'operation_finished'; id: string }
  | SessionDelivery
  | { kind: 'terminal'; id: string; event: ShellEvent }
  | { kind: 'progress'; operation: string; event: Progress }
  | { kind: 'authentication'; id: string; prompt: AuthPrompt }
  | { kind: 'notice'; message: string }
  | {
      kind: 'configuration_sync';
      server_id: string;
      server: string;
      revision: number;
      status: 'pending' | 'applied' | 'conflict' | 'failed' | 'unconfirmed';
      message: string;
    }
  | {
      kind: 'server_invalidated';
      server_id: string;
      server: string;
      next_name: string | null;
      endpoint_changed: boolean;
    }
  | { kind: 'catalog_changed' | 'updates_changed' | 'close_requested' | 'native_account_changed' };
export interface Preferences {
  sidebar_width: number;
  editor_width: number;
  terminal_height: number;
  tree_split: number;
  codex_program: string | null;
  selected_workspace: [string, string] | null;
  sidebar_visible: boolean;
  editor_visible: boolean;
  terminal_visible: boolean;
  conversation_header_collapsed: boolean;
  workspaces_collapsed: boolean;
  files_collapsed: boolean;
  collapsed_nodes: string[];
  pinned_sessions: string[];
}
export interface NativeStatus {
  program: string;
  version: string;
  account: { logged_in: boolean; email: string | null; plan: string | null };
}
export interface SessionStreamOpening {
  stream_id: string;
  epoch: string;
  checkpoint_seq: string;
}
export type SessionDelivery = {
  stream_id: string;
  session_id: string;
  epoch: string;
} & (
  | { kind: 'session_batch'; first_seq: string; last_seq: string; entries: SessionEvent[] }
  | { kind: 'session_checkpoint'; through_seq: string; snapshot: SessionSnapshot; pending_controls: SessionEvent[] }
);
export type SessionOpened =
  | (SessionStreamOpening & {
      status: 'open';
      has_history: boolean;
      session: Session;
      settings: Settings;
      models: Model[];
      snapshot: SessionSnapshot;
    })
  | { status: 'trust'; preparation: string; server: string; path: string; names: string[]; user_names: string[] };
export interface HistoryPage {
  session: Session;
  turns: {
    id: string;
    status: string;
    timing: TurnTiming;
    items_before?: boolean;
    items: {
      id: string;
      kind: string;
      text: string;
      tool?: ToolItem;
      client_id: string | null;
      phase: string | null;
      sent_at: number | null;
      delivery?: string | null;
      questions?: AsyncQuestion[];
    }[];
  }[];
  next_cursor: string | null;
}
export interface McpConfig {
  revision: string | null;
  servers: { name: string; definition: string }[];
}
export type ExtensionSelection = { disabled_mcp: string[]; disabled_skills: string[] };
export type LocalExtension = { id: string; name: string; enabled_in_codex: boolean };
export type LocalExtensions = { mcp: LocalExtension[]; skills: LocalExtension[]; selection: ExtensionSelection };
export type ExtensionScope = 'global' | 'server' | 'workspace';
export type McpRoute = 'local' | 'remote' | 'off';
export type SkillRoute = 'remote' | 'local_sync' | 'off';
export type ExtensionRules = { mcp: Record<string, McpRoute>; skills: Record<string, SkillRoute> };
export type ExtensionRouteChange =
  { kind: 'mcp'; name: string; route: McpRoute | null } | { kind: 'skill'; name: string; route: SkillRoute | null };
export interface ExtensionEntry {
  name: string;
  source: 'local' | 'remote_user' | 'remote_workspace';
  enabled: boolean;
  path: string | null;
  description: string | null;
}
export interface ExtensionCatalog {
  local: LocalExtensions;
  mcp: ExtensionEntry[];
  skills: ExtensionEntry[];
  rules: Record<ExtensionScope, ExtensionRules>;
  warnings: string[];
}
export interface McpStatus {
  name: string;
  status: string;
  authentication: string;
  tools: number;
}
export interface ConfigReport {
  saved_revision: number;
  applied_revision: number | null;
  items: { key: string; value: unknown; application_state: string }[];
}

export interface SessionSnapshot {
  status: SessionStatus;
  current_turn: TurnState | null;
  goal: Goal | null;
  plan: Plan | null;
  settings: Settings;
  environment: Environment;
  turn: string | null;
  pending: SessionEvent[];
  closed: boolean;
}
