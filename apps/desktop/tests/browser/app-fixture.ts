import { emptyStatus } from '../../src/bridge/session';
import type {
  Catalog,
  Preferences,
  SessionDelivery,
  SessionEvent,
  SessionOpened,
  Settings,
} from '../../src/bridge/types';
import type { UpdateSnapshot } from '../../src/bridge/updates';
import { fixturesCatalog, server } from './fixtures';

export const preferences: Preferences = {
  sidebar_width: 240,
  editor_width: 420,
  terminal_height: 240,
  tree_split: 0.6,
  codex_program: null,
  selected_workspace: null,
  sidebar_visible: true,
  editor_visible: false,
  terminal_visible: false,
  conversation_header_collapsed: false,
  workspaces_collapsed: false,
  files_collapsed: false,
  collapsed_nodes: [],
  pinned_sessions: [],
};
export const update: UpdateSnapshot = {
  mode: 'notify',
  last_checked: null,
  latest: null,
  current_version: '0.8.2',
  installed_version: '0.8.2',
  path: '/fixture/app',
  can_install: false,
  busy: false,
  available: false,
  restart_required: false,
};
export const emptyHostCatalog = { commands: [], environments: [], projects: [] };
export const settings: Settings = {
  mode: 'agent',
  model: 'fixture',
  effort: null,
  full_access: false,
  approval_policy: 'on-request',
  reviewer: 'user',
};
export const workspace = { server_id: server.id, server: server.name, path: '/projects/demo', used_at: 1 };
export const catalog: Catalog = {
  ...fixturesCatalog,
  servers: [server],
  workspaces: [workspace],
  sessions: [
    {
      server_id: server.id,
      server: server.name,
      session: {
        id: 'saved-session',
        title: 'Saved fixture session',
        cwd: workspace.path,
        created_at: 1,
        updated_at: 2,
        archived: false,
        state: 'idle',
      },
    },
  ],
};

export const opened: Extract<SessionOpened, { status: 'open' }> = {
  status: 'open',
  stream_id: 'fixture-stream',
  epoch: '1',
  checkpoint_seq: '0',
  has_history: true,
  session: catalog.sessions[0].session,
  settings,
  models: [],
  snapshot: {
    settings,
    environment: { status: 'ready' },
    status: emptyStatus(),
    goal: null,
    plan: null,
    turn: null,
    current_turn: null,
    pending: [],
    closed: false,
  },
};

export function sessionBatch(event: SessionEvent, sessionId: string, seq: number): SessionDelivery {
  return {
    kind: 'session_batch',
    stream_id: opened.stream_id,
    session_id: sessionId,
    epoch: opened.epoch,
    first_seq: String(seq),
    last_seq: String(seq),
    entries: [event],
  };
}
