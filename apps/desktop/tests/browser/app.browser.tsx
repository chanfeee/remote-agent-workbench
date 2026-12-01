import { beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import App from '../../src/app/App';
import type { Commands } from '../../src/bridge/commands';
import { defaultAppPreferences } from '../../src/bridge/preferences';
import type { AppEvent, AuthPrompt, Catalog, Preferences, SessionEvent, SessionOpened } from '../../src/bridge/types';
import type { UpdateSnapshot } from '../../src/bridge/updates';
import { catalog, opened, preferences, sessionBatch, settings, update, workspace } from './app-fixture';
import { fixturesCatalog, server } from './fixtures';
import { render } from './render';

const bridge = vi.hoisted(() => ({
  invoke: vi.fn(),
  attach: vi.fn(),
  listeners: new Set<(event: AppEvent) => unknown>(),
}));
vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: bridge.invoke,
  attach: bridge.attach,
  listen: (fn: (event: AppEvent) => unknown) => {
    bridge.listeners.add(fn);
    return () => {
      bridge.listeners.delete(fn);
    };
  },
  watchFullscreen: (update: (value: boolean) => void) => {
    update(false);
    return () => {};
  },
  onFileDrag: async () => () => {},
}));

let current: Catalog, currentUpdate: UpdateSnapshot, seq: number;
const openSession = vi.fn();
const confirmTrust = vi.fn();
const readHistory = vi.fn();

beforeEach(() => {
  current = fixturesCatalog;
  currentUpdate = update;
  openSession.mockReset().mockResolvedValue(opened);
  confirmTrust.mockReset().mockResolvedValue(opened);
  readHistory.mockReset().mockResolvedValue({ session: opened.session, turns: [], next_cursor: null });
  seq = 0;
  bridge.attach.mockReset().mockResolvedValue(null);
  bridge.invoke
    .mockReset()
    .mockImplementation(async (command: keyof Commands, args?: { value?: Preferences; path?: string }) => {
      switch (command) {
        case 'app_preferences':
          return defaultAppPreferences;
        case 'preferences':
          return args?.value ?? preferences;
        case 'catalog':
          return current;
        case 'update_status':
          return currentUpdate;
        case 'session_defaults':
          return { settings, models: [] };
        case 'session_open':
          return openSession(args);
        case 'session_trust':
          return confirmTrust(args);
        case 'session_history':
          return readHistory(args);
        case 'session_status':
          return opened.snapshot;
        case 'workspace_open':
          return { id: `workspace-${openSession.mock.calls.length}`, server: server.name, path: workspace.path };
        case 'server_trust_identity':
          return { server: server.name, identity: 'new-identity', rebound_sessions: 1 };
        case 'file_context_open':
          return { id: 'files', server: server.name, path: args?.path ?? '/', kind: 'server' };
        case 'file_list':
          return { entries: [], truncated: false };
        case 'transfer_list':
          return [];
        case 'session_stream_ready':
        case 'session_ack':
        case 'session_stream_resync':
        case 'authentication_answer':
        case 'close_window':
        case 'new_window':
        case 'server_remove':
        case 'workspace_remove':
        case 'session_metadata':
        case 'cancel_operation':
        case 'file_context_close':
        case 'workspace_close':
          return undefined;
        default:
          if (command === 'host_catalog') return { commands: [], environments: [], projects: [] };
          throw new Error('Unexpected mock bridge command: ' + command);
      }
    });
});

function emit(event: AppEvent) {
  for (const listener of bridge.listeners) listener(event);
}

function emitSession(event: SessionEvent, sessionId = opened.session.id) {
  emit(sessionBatch(event, sessionId, sessionId === opened.session.id ? ++seq : 1));
}

it('opens and cancels the server form from the empty application home', async () => {
  render(<App />);
  const start = page.getByRole('region', { name: 'Start working' });
  await start.getByRole('button', { name: 'Add server', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Add server' });
  await expect.element(dialog).toBeVisible();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(dialog).not.toBeInTheDocument();
  expect(bridge.invoke.mock.calls.some(([name]) => name === 'server_save')).toBe(false);
});

it('keeps configuration outcomes separate by server and ignores older revisions', async () => {
  render(<App />);
  await expect.element(page.getByRole('region', { name: 'Start working' })).toBeVisible();
  const pending = 'Server settings saved locally. Remote synchronization is pending.';
  const applied = 'Server settings applied remotely.';
  const conflict = 'Server settings were saved locally, but the remote configuration revision conflicts with them.';
  const unconfirmed = 'Server settings were saved locally. Remote application could not be confirmed.';
  const sync = (
    server: string,
    revision: number,
    status: 'pending' | 'applied' | 'conflict' | 'unconfirmed',
    message: string,
  ) => emit({ kind: 'configuration_sync', server_id: `id-${server}`, server, revision, status, message });
  const primary = page.getByRole('status', { name: 'fixture-a' });
  const secondary = page.getByRole('status', { name: 'fixture-b' });
  sync('fixture-a', 2, 'pending', pending);
  sync('fixture-b', 1, 'pending', pending);
  sync('fixture-a', 3, 'pending', pending);
  sync('fixture-a', 2, 'applied', applied);
  sync('fixture-b', 1, 'applied', applied);
  await expect.element(primary).toHaveTextContent(`fixture-a ${pending}`);
  await expect.element(secondary).toHaveTextContent(`fixture-b ${applied}`);
  sync('fixture-a', 3, 'applied', applied);
  sync('fixture-a', 3, 'pending', pending);
  await expect.element(primary).toHaveTextContent(`fixture-a ${applied}`);
  sync('fixture-a', 4, 'conflict', conflict);
  sync('fixture-a', 3, 'applied', applied);
  const failure = page.getByRole('alert', { name: 'fixture-a' });
  await expect.element(failure).toHaveTextContent(`fixture-a ${conflict} Revision 4`);
  await failure.getByRole('button', { name: 'Dismiss notice' }).click();
  sync('fixture-a', 4, 'pending', pending);
  await expect.element(failure).not.toBeInTheDocument();
  sync('fixture-a', 5, 'unconfirmed', unconfirmed);
  await expect.element(failure).toHaveTextContent(`fixture-a ${unconfirmed}`);
  await expect.element(secondary).toHaveTextContent(`fixture-b ${applied}`);
});

it('toggles the sidebar with the window shortcut and persists the new visibility', async () => {
  render(<App />);
  const tree = page.getByRole('region', { name: 'Connections and sessions' });
  await expect.element(tree).toBeVisible();
  await userEvent.keyboard('{Control>}b{/Control}');
  await expect.element(tree).not.toBeInTheDocument();
  await expect
    .poll(() =>
      bridge.invoke.mock.calls.some(([name, args]) => name === 'preferences' && args.value?.sidebar_visible === false),
    )
    .toBe(true);
  await page.getByRole('button', { name: /^Toggle sidebar/ }).click();
  await expect.element(tree).toBeVisible();
});

it('filters the connection tree and keeps search folding separate from saved folding', async () => {
  current = catalog;
  render(<App />);
  const search = page.getByRole('textbox', { name: 'Search workspaces and sessions' });
  const saved = page.getByRole('treeitem', { name: /^Saved fixture session/ });
  await search.fill('nonmatching fixture');
  await expect.element(saved).not.toBeInTheDocument();
  await expect.element(page.getByText('No matching workspaces or sessions.')).toBeVisible();
  await search.fill('Saved fixture session');
  await expect.element(saved).toBeVisible();
  await page.getByRole('button', { name: 'Toggle server contents' }).click();
  await expect.element(saved).not.toBeInTheDocument();
  await search.fill('');
  await expect.element(saved).toBeVisible();
});

it('starts a draft from a chosen workspace and keeps the draft when collapsing the heading', async () => {
  current = catalog;
  render(<App />);
  await page
    .getByRole('region', { name: 'Start working' })
    .getByRole('button', { name: 'New session', exact: true })
    .click();
  await page
    .getByRole('dialog', { name: 'Choose a workspace' })
    .getByRole('button', { name: 'fixture · /projects/demo' })
    .click();
  const input = page.getByRole('textbox', { name: 'Message Codex' });
  await input.fill('Keep this fixture draft');
  await page.getByRole('button', { name: 'Hide conversation title' }).click();
  await expect
    .element(page.getByRole('button', { name: 'Show conversation title' }))
    .toHaveAttribute('aria-expanded', 'false');
  await expect.element(input).toHaveValue('Keep this fixture draft');
  expect(bridge.invoke).toHaveBeenCalledWith('workspace_open', {
    server: server.name,
    path: workspace.path,
    operationId: expect.any(String),
  });
  expect(bridge.invoke.mock.calls.some(([name]) => name === 'session_open')).toBe(false);
});

it('routes the sidebar version indicator directly to the update settings', async () => {
  currentUpdate = { ...update, latest: { version: '9.0.0', url: 'https://example.invalid/releases' }, available: true };
  render(<App />);
  await page.getByRole('button', { name: /^Update available/ }).click();
  const settings = page.getByRole('dialog', { name: 'Settings' });
  await expect
    .element(settings.getByRole('button', { name: 'Updates', exact: true }))
    .toHaveAttribute('aria-current', 'page');
  await expect.element(settings.getByRole('button', { name: 'Check for Updates' })).toBeVisible();
});

it('submits a fixture host verification and removes authentication prompts ended by the bridge', async () => {
  const prompt = (id: string, kind: AuthPrompt['kind'], message: string) =>
    emit({ kind: 'authentication', id, prompt: { kind, message, target: 'fixture.invalid' } });
  render(<App />);
  await expect.element(page.getByRole('region', { name: 'Start working' })).toBeVisible();
  prompt('fixture-host', 'host_key', 'Fixture fingerprint SHA256:TEST');
  const verify = page.getByRole('dialog', { name: 'Verify SSH host' });
  await expect.element(verify.getByText('Fixture fingerprint SHA256:TEST')).toBeVisible();
  await verify.getByRole('button', { name: 'Trust and connect' }).click();
  expect(bridge.invoke).toHaveBeenCalledWith('authentication_answer', { id: 'fixture-host', answer: 'yes' });
  prompt('fixture-2fa', 'challenge', 'Press Enter');
  const challenge = page.getByRole('dialog', { name: 'SSH verification' });
  await expect.element(challenge.getByLabelText('Response')).toHaveAttribute('type', 'password');
  await challenge.getByRole('button', { name: 'Connect' }).click();
  expect(bridge.invoke).toHaveBeenCalledWith('authentication_answer', { id: 'fixture-2fa', answer: '' });
  prompt('fixture-password', 'password', 'Fixture password prompt');
  const password = page.getByRole('dialog', { name: 'SSH authentication' });
  await expect.element(password).toBeVisible();
  emit({ kind: 'authentication_ended', id: 'fixture-password' });
  await expect.element(password).not.toBeInTheDocument();
});

it('shows a startup failure in the shell instead of presenting a ready workspace', async () => {
  bridge.attach.mockRejectedValueOnce(new Error('Fixture bridge unavailable'));
  render(<App />);
  await expect.element(page.getByRole('alert')).toHaveTextContent('Fixture bridge unavailable');
  await expect.element(page.getByRole('region', { name: 'Start working' })).not.toBeInTheDocument();
  expect(bridge.invoke).not.toHaveBeenCalled();
});

it('selects the server home and uses tree keys to focus the first and last row', async () => {
  current = catalog;
  render(<App />);
  const serverRow = page.getByRole('treeitem', { name: /^fixture/ });
  await serverRow.dblClick();
  const home = page.getByRole('region', { name: 'Server home' });
  await expect.element(home.getByRole('navigation', { name: 'Server workspaces' })).toBeVisible();
  await userEvent.keyboard('{End}');
  const sessionRow = page.getByRole('treeitem', { name: /^Saved fixture session/ });
  await expect.element(sessionRow).toHaveFocus();
  await userEvent.keyboard('{Home}');
  await expect.element(serverRow).toHaveFocus();
});

it('requires confirmation before removing fixture servers and workspaces', async () => {
  current = catalog;
  render(<App />);
  const serverRow = page.getByRole('treeitem', { name: /^fixture/ });
  await serverRow.click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Remove server…' }).click();
  const removeServer = page.getByRole('dialog', { name: 'Remove fixture?' });
  await removeServer.getByRole('button', { name: 'Cancel' }).click();
  expect(bridge.invoke.mock.calls.some(([name]) => name === 'server_remove')).toBe(false);
  const workspaceRow = page.getByRole('treeitem', { name: 'demo', exact: true });
  await workspaceRow.click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Remove workspace…' }).click();
  await page
    .getByRole('dialog', { name: 'Remove workspace?' })
    .getByRole('button', { name: 'Remove workspace' })
    .click();
  expect(bridge.invoke).toHaveBeenCalledWith('workspace_remove', { server: server.name, path: workspace.path });
});

it('renames and archives a cached session through its context menu', async () => {
  current = catalog;
  render(<App />);
  const row = page.getByRole('treeitem', { name: /^Saved fixture session/ });
  const choose = async (name: string) => {
    await row.click({ button: 'right' });
    await page.getByRole('menuitem', { name, exact: true }).click();
  };
  await choose('Rename…');
  const rename = page.getByRole('dialog', { name: 'Rename session' });
  const input = rename.getByRole('textbox', { name: 'Name' });
  await expect.element(input).toHaveValue('Saved fixture session');
  await input.fill('Renamed fixture');
  await rename.getByRole('button', { name: 'Save' }).click();
  await choose('Archive');
  expect(bridge.invoke.mock.calls.filter(([name]) => name === 'session_metadata')).toEqual([
    ['session_metadata', { id: 'saved-session', name: 'Renamed fixture', archived: null }],
    ['session_metadata', { id: 'saved-session', name: null, archived: true }],
  ]);
});

it('acknowledges a blocked window close and preserves the unsent draft', async () => {
  current = catalog;
  render(<App />);
  await page
    .getByRole('region', { name: 'Start working' })
    .getByRole('button', { name: 'New session', exact: true })
    .click();
  await page.getByRole('button', { name: 'fixture · /projects/demo' }).click();
  const input = page.getByRole('textbox', { name: 'Message Codex' });
  await input.fill('Keep this text');
  emit({ kind: 'close_requested' });
  const close = page.getByRole('dialog', { name: 'Discard unsent messages?' });
  await close.getByRole('button', { name: 'Keep editing' }).click();
  expect(bridge.invoke).toHaveBeenCalledWith('close_window', { cancel: true });
  await expect.element(input).toHaveValue('Keep this text');
});

async function openSavedSession() {
  current = catalog;
  render(<App />);
  await page.getByRole('treeitem', { name: /^Saved fixture session/ }).click();
}

it('opens file changes in the resizable editor sidebar and preserves the conversation draft', async () => {
  await openSavedSession();
  const input = page.getByRole('textbox', { name: 'Message Codex' });
  await input.fill('Fixture draft stays here');
  emitSession({
    type: 'tool_changed',
    turn_id: 'fixture-turn',
    item: {
      id: 'patch',
      kind: 'fileChange',
      title: 'Fixture changes',
      status: 'completed',
      output: '',
      changes: [{ path: 'src/fixture.rs', diff: '@@ -1 +1 @@\n-before\n+after' }],
    },
  });
  await expect.element(page.getByRole('button', { name: /^Fixture changes/ })).not.toBeInTheDocument();
  await page.getByRole('button', { name: 'src/fixture.rs' }).click();
  const sidebar = page.getByRole('complementary', { name: 'Editor sidebar' });
  await expect.element(sidebar.getByRole('region', { name: 'File changes' })).toBeVisible();
  const resize = page.getByRole('separator', { name: 'Resize editor' });
  resize.element().focus();
  await userEvent.keyboard('{ArrowLeft}');
  await expect.element(resize).toHaveAttribute('aria-valuenow', String(preferences.editor_width + 8));
  await expect.element(input).toHaveValue('Fixture draft stays here');
  await sidebar.getByRole('button', { name: 'Back to editor' }).click();
  await expect.element(sidebar).not.toBeInTheDocument();
  expect(bridge.invoke.mock.calls.some(([name]) => name === 'new_window')).toBe(false);
});

it('trusts the new server identity before retrying and activates the composer while history loads', async () => {
  let rejectHistory!: (error: Error) => void;
  readHistory.mockImplementationOnce(
    () =>
      new Promise((_, reject) => {
        rejectHistory = reject;
      }),
  );
  openSession.mockRejectedValueOnce({ code: 'REMOTE_IDENTITY_CHANGED', message: 'Fixture identity changed' });
  await openSavedSession();
  await expect.element(page.getByRole('alert').getByText('Fixture identity changed')).toBeVisible();
  await page.getByRole('button', { name: 'Trust new identity & retry', exact: true }).click();
  await expect.element(page.getByRole('textbox', { name: 'Message Codex' })).toBeVisible();
  const trusted = bridge.invoke.mock.calls.find(([command]) => command === 'server_trust_identity');
  expect(trusted?.[1].name).toBe(server.name);
  const commands = bridge.invoke.mock.calls.map(([command]) => command);
  expect(commands.join(' ')).toMatch(/session_open .*server_trust_identity .*catalog .*workspace_open .*session_open/);
  expect(bridge.invoke).toHaveBeenCalledWith('session_history', { id: 'saved-session', cursor: null });
  await expect.element(page.getByText('Loading history…', { exact: true })).toBeVisible();
  await expect.element(page.getByText('What would you like to work on?')).not.toBeInTheDocument();
  rejectHistory(new Error('Read failed'));
  await page.getByRole('button', { name: 'Retry loading history' }).click();
  await expect.element(page.getByText('What would you like to work on?')).toBeVisible();
});

it('offers takeover for an occupied session and retries with the acknowledged flag', async () => {
  openSession.mockRejectedValueOnce({ code: 'SESSION_IN_USE', message: 'Fixture is already open' });
  await openSavedSession();
  const dialog = page.getByRole('dialog', { name: 'Take over this session?' });
  await dialog.getByRole('button', { name: 'Take over', exact: true }).click();
  await expect.element(page.getByRole('textbox', { name: 'Message Codex' })).toBeVisible();
  expect(openSession.mock.calls.map(([args]) => args.input.takeover)).toEqual([false, true]);
});

it('chooses the local MCP source and then explicitly approves a mocked project trust request', async () => {
  openSession
    .mockRejectedValueOnce({ code: 'MCP_NAME_CONFLICT', message: 'Fixture MCP conflict' })
    .mockResolvedValueOnce({
      status: 'trust',
      preparation: 'fixture-preparation',
      names: ['fixture-mcp'],
      user_names: [],
      server: server.name,
      path: workspace.path,
    });
  await openSavedSession();
  await page
    .getByRole('dialog', { name: 'Choose MCP configuration' })
    .getByRole('button', { name: 'Use local' })
    .click();
  const trust = page.getByRole('dialog', { name: 'Trust project MCP servers?' });
  await expect.element(trust.getByText(/fixture-mcp/)).toBeVisible();
  await trust.getByRole('button', { name: 'Trust and continue' }).click();
  await expect.element(page.getByRole('textbox', { name: 'Message Codex' })).toBeVisible();
  expect(openSession.mock.calls.map(([args]) => args.input.mcp_source)).toEqual([null, 'local']);
  expect(confirmTrust).toHaveBeenCalledExactlyOnceWith({
    preparation: 'fixture-preparation',
    accept: true,
    operationId: expect.any(String),
  });
});

it('cancels the current operation and keeps other operations visible after its completion event', async () => {
  render(<App />);
  await expect.element(page.getByRole('region', { name: 'Start working' })).toBeVisible();
  emit({ kind: 'progress', operation: 'first', event: { type: 'stage', data: 'Fixture first operation' } });
  emit({ kind: 'progress', operation: 'second', event: { type: 'stage', data: 'Fixture second operation' } });
  const multiple = page.getByRole('button', { name: 'Show 2 active operations' });
  await multiple.click();
  const operations = page.getByRole('dialog', { name: 'Active operations' });
  await expect.element(operations.getByText('Fixture first operation', { exact: true })).toBeVisible();
  await expect.element(operations.getByText('Fixture second operation', { exact: true })).toBeVisible();
  await multiple.click();
  await expect.element(operations).not.toBeInTheDocument();
  await page.getByLabelText('Workspace status').getByRole('button', { name: 'Cancel operation' }).click();
  expect(bridge.invoke).toHaveBeenCalledWith('cancel_operation', { id: 'second' });
  emit({ kind: 'operation_finished', id: 'second' });
  await expect.element(multiple).not.toBeInTheDocument();
  await expect.element(page.getByText('Fixture first operation', { exact: true })).toBeVisible();
});

it('keeps the newer server selection when an older session-open result arrives late', async () => {
  let finish!: (value: SessionOpened) => void;
  openSession.mockImplementationOnce(
    () =>
      new Promise<SessionOpened>((resolve) => {
        finish = resolve;
      }),
  );
  await openSavedSession();
  await expect.element(page.getByText('Loading conversation…', { exact: true })).toBeInTheDocument();
  await expect.poll(() => openSession.mock.calls.length).toBe(1);
  await page.getByRole('treeitem', { name: /^fixture/ }).dblClick();
  const home = page.getByRole('region', { name: 'Server home' });
  await expect.element(home).toBeVisible();
  finish(opened);
  await expect.poll(() => bridge.invoke.mock.calls.some(([name]) => name === 'session_history')).toBe(true);
  await expect.element(home).toBeVisible();
  await expect.element(page.getByRole('textbox', { name: 'Message Codex' })).not.toBeInTheDocument();
});

it('cancels the pending session open and leaves it available for a new attempt', async () => {
  let reject!: (reason: unknown) => void;
  openSession.mockImplementationOnce(
    () =>
      new Promise<SessionOpened>((_, fail) => {
        reject = fail;
      }),
  );
  await openSavedSession();
  const loading = page.getByText('Loading conversation…', { exact: true });
  await expect.element(loading).toBeVisible();
  await expect.poll(() => openSession.mock.calls.length).toBe(1);
  const id = openSession.mock.calls[0][0].operationId;
  emit({ kind: 'progress', operation: id, event: { type: 'stage', data: 'connect_execution' } });
  const cancel = page.getByLabelText('Workspace status').getByRole('button', { name: 'Cancel operation' });
  await cancel.click();
  expect(bridge.invoke).toHaveBeenCalledWith('cancel_operation', { id });
  reject({ code: 'OPERATION_CANCELLED', message: 'Fixture cancelled' });
  emit({ kind: 'operation_finished', id });
  await expect.element(loading).not.toBeInTheDocument();
  await expect.element(page.getByRole('textbox', { name: 'Message Codex' })).not.toBeInTheDocument();
  await page.getByRole('treeitem', { name: /^Saved fixture session/ }).click();
  await expect.element(page.getByRole('textbox', { name: 'Message Codex' })).toBeVisible();
});

it('keeps streamed replies in their conversation through a simulated reconnect', async () => {
  await openSavedSession();
  const input = page.getByRole('textbox', { name: 'Message Codex' });
  const outage = { status: 'reconnecting', attempt: 1, max_attempts: 3, retry_in_ms: 1000 } as const;
  const message = (text: string, complete: boolean, id = opened.session.id) =>
    emitSession({ type: 'message', item_id: 'stream', turn_id: 'fixture-turn', phase: null, text, complete }, id);
  await input.fill('Draft during reconnect');
  emitSession({ type: 'environment_changed', state: outage });
  const status = page.getByLabelText('Workspace status').getByRole('status');
  message('Fixture partial reply', false);
  message('Reply from another session', true, 'other-session');
  await expect.element(page.getByText('Fixture partial reply', { exact: true })).toBeVisible();
  const reconnecting = 'Reconnecting to remote execution environment · attempt 1/3 · retry in 1s';
  await expect.element(status).toHaveTextContent(reconnecting);
  emitSession({ type: 'environment_changed', state: { status: 'ready' } });
  emit({ kind: 'notice', message: 'Fixture action failed' });
  await expect.element(page.getByRole('alert').getByText('Fixture action failed')).toBeVisible();
  await expect.element(status).toHaveTextContent('Ready');
  message('Fixture completed reply', true);
  await expect.element(page.getByText('Fixture completed reply', { exact: true })).toBeVisible();
  await expect.element(page.getByText('Reply from another session')).not.toBeInTheDocument();
  await expect.element(input).toHaveValue('Draft during reconnect');
});

it('can decline project MCP trust after choosing the remote configuration', async () => {
  openSession
    .mockRejectedValueOnce({ code: 'MCP_NAME_CONFLICT', message: 'Fixture MCP conflict' })
    .mockResolvedValueOnce({
      status: 'trust',
      preparation: 'untrusted-fixture',
      names: ['fixture-mcp'],
      user_names: [],
      server: server.name,
      path: workspace.path,
    });
  confirmTrust.mockResolvedValueOnce(null);
  await openSavedSession();
  await page
    .getByRole('dialog', { name: 'Choose MCP configuration' })
    .getByRole('button', { name: 'Use remote' })
    .click();
  const trust = page.getByRole('dialog', { name: 'Trust project MCP servers?' });
  await trust.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect.element(page.getByText('Loading conversation…', { exact: true })).not.toBeInTheDocument();
  expect(openSession.mock.calls.map(([args]) => args.input.mcp_source)).toEqual([null, 'remote']);
  expect(confirmTrust).toHaveBeenCalledExactlyOnceWith({
    preparation: 'untrusted-fixture',
    accept: false,
    operationId: expect.any(String),
  });
  expect(bridge.invoke.mock.calls.some(([name]) => name === 'session_history')).toBe(false);
});
