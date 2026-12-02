import { beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import App from '../../src/app/App';
import type { Commands } from '../../src/bridge/commands';
import { emptyTiming, type SessionAction } from '../../src/bridge/session';
import { defaultAppPreferences } from '../../src/bridge/preferences';
import type { AppEvent, Catalog, HistoryPage, Preferences, SessionEvent } from '../../src/bridge/types';
import { catalog, opened, preferences, sessionBatch, settings, update, workspace } from './app-fixture';
import { server } from './fixtures';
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
    return () => bridge.listeners.delete(fn);
  },
  watchFullscreen: (updateFullscreen: (value: boolean) => void) => {
    updateFullscreen(false);
    return () => {};
  },
  onFileDrag: async () => () => {},
}));

let current: Catalog;
let sequence: number;
let sessionActions: SessionAction[];
let nextAction: (() => Promise<void>) | null;

const history: HistoryPage = {
  session: opened.session,
  next_cursor: null,
  turns: [
    {
      id: 'saved-turn',
      status: 'completed',
      timing: emptyTiming(),
      items: [
        {
          id: 'saved-user',
          kind: 'userMessage',
          text: 'Saved history message',
          client_id: null,
          sent_at: null,
          phase: null,
        },
        {
          id: 'saved-answer',
          kind: 'agentMessage',
          text: 'Saved history answer',
          client_id: null,
          sent_at: null,
          phase: 'final_answer',
        },
      ],
    },
  ],
};

function emit(event: AppEvent) {
  for (const listener of bridge.listeners) listener(event);
}

function emitSession(event: SessionEvent) {
  emit(sessionBatch(event, opened.session.id, ++sequence));
}

beforeEach(() => {
  current = catalog;
  sequence = 0;
  sessionActions = [];
  nextAction = null;
  bridge.attach.mockReset().mockResolvedValue(null);
  bridge.invoke.mockReset().mockImplementation(async (command: keyof Commands, args?: { value?: Preferences }) => {
    switch (command) {
      case 'app_preferences':
        return defaultAppPreferences;
      case 'preferences':
        return args?.value ?? preferences;
      case 'catalog':
        return current;
      case 'update_status':
        return update;
      case 'session_defaults':
        return { settings, models: [] };
      case 'session_open':
        return opened;
      case 'session_history':
        return history;
      case 'jobs_list':
        return { jobs: [], next_cursor: null };
      case 'session_status':
        return opened.snapshot;
      case 'session_action': {
        const { id, action } = args as unknown as { id: string; action: SessionAction };
        sessionActions.push(action);
        if (nextAction) {
          const run = nextAction;
          nextAction = null;
          await run();
        }
        if (id === opened.session.id && action.action === 'disconnect')
          emitSession({ type: 'environment_changed', state: { status: 'disconnected' } });
        if (id === opened.session.id && action.action === 'reconnect')
          emitSession({ type: 'environment_changed', state: { status: 'ready' } });
        return undefined;
      }
      case 'workspace_open':
        return { id: 'fixture-workspace', server: server.name, path: workspace.path };
      case 'session_stream_ready':
      case 'session_ack':
      case 'session_stream_resync':
      case 'file_context_open':
      case 'file_list':
      case 'transfer_list':
      case 'workspace_close':
      case 'file_context_close':
      case 'authentication_answer':
      case 'session_metadata':
        return undefined;
      default:
        if (command === 'host_catalog') return { commands: [], environments: [], projects: [] };
        throw new Error(`Unexpected mock bridge command: ${command}`);
    }
  });
});

async function openSavedSession() {
  render(<App />);
  await page.getByRole('treeitem', { name: /^Saved fixture session/ }).click();
  await expect.element(page.getByRole('textbox', { name: 'Message Codex' })).toBeVisible();
  await expect.element(page.getByText('Saved history message', { exact: true })).toBeVisible();
}

it('disconnects and explicitly reconnects the selected chat without opening or replacing its history and draft', async () => {
  await openSavedSession();
  const footer = page.getByLabelText('Workspace status');
  const input = page.getByRole('textbox', { name: 'Message Codex' });
  await input.fill('Keep this draft');
  const opensBefore = bridge.invoke.mock.calls.filter(([name]) => name === 'session_open').length;

  await footer.getByRole('button', { name: 'Disconnect session' }).click();
  await expect.element(footer.getByRole('status')).toHaveTextContent('Manually disconnected');
  await expect.element(footer).toHaveAttribute('data-session-id', opened.session.id);
  await expect.element(page.getByText('Saved history message', { exact: true })).toBeVisible();
  await expect.element(page.getByText('Saved history answer', { exact: true })).toBeVisible();
  await expect.element(input).toHaveValue('Keep this draft');
  expect(sessionActions).toEqual([{ action: 'disconnect' }]);
  expect(bridge.invoke.mock.calls.filter(([name]) => name === 'session_open')).toHaveLength(opensBefore);

  await footer.getByRole('button', { name: 'Reconnect session' }).click();
  await expect.element(footer.getByRole('status')).toHaveTextContent('Ready');
  await expect.element(footer).toHaveAttribute('data-session-id', opened.session.id);
  await expect.element(page.getByText('Saved history message', { exact: true })).toBeVisible();
  await expect.element(input).toHaveValue('Keep this draft');
  expect(sessionActions).toEqual([{ action: 'disconnect' }, { action: 'reconnect' }]);
  expect(bridge.invoke.mock.calls.filter(([name]) => name === 'session_open')).toHaveLength(opensBefore);
});

it('keeps disconnect available during automatic reconnect and confirms active remote work', async () => {
  await openSavedSession();
  emitSession({ type: 'turn_started', id: 'active-turn', timing: emptyTiming() });
  emitSession({
    type: 'environment_changed',
    state: { status: 'reconnecting', attempt: 1, max_attempts: 10, retry_in_ms: 5000 },
  });
  const footer = page.getByLabelText('Workspace status');
  const disconnect = footer.getByRole('button', { name: 'Disconnect session' });
  await expect.element(disconnect).toBeVisible();
  await disconnect.click();

  const confirmation = page.getByRole('dialog', { name: 'Disconnect this session?' });
  await expect
    .element(
      confirmation.getByText(
        'Disconnect remote execution for this session? Running remote commands may be interrupted. This chat, history, and draft will stay open.',
        { exact: true },
      ),
    )
    .toBeVisible();
  expect(sessionActions).toEqual([]);
  await confirmation.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(confirmation).not.toBeInTheDocument();
  expect(sessionActions).toEqual([]);

  await disconnect.click();
  const confirm = page.getByRole('dialog', { name: 'Disconnect this session?' });
  await confirm.getByRole('button', { name: 'Disconnect session' }).click();
  await expect.element(footer.getByRole('status')).toHaveTextContent('Manually disconnected');
  await expect.element(footer).toHaveAttribute('data-session-id', opened.session.id);
  await expect.element(page.getByText('Saved history message', { exact: true })).toBeVisible();
  await expect.element(page.getByText('Working', { exact: true })).toBeVisible();
  expect(sessionActions).toEqual([{ action: 'disconnect' }]);
  expect(bridge.invoke.mock.calls.filter(([name]) => name === 'session_open')).toHaveLength(1);
});

it('keeps the existing retry diagnostic instead of offering disconnect when attention is required', async () => {
  await openSavedSession();
  emitSession({
    type: 'environment_changed',
    state: {
      status: 'action_required',
      code: 'RECOVERY_RETRIES_EXHAUSTED',
      message: 'Fixture recovery needs attention',
    },
  });
  const footer = page.getByLabelText('Workspace status');
  await expect.element(footer.getByRole('status')).toHaveTextContent('Fixture recovery needs attention');
  await expect.element(footer.getByRole('button', { name: 'Disconnect session' })).not.toBeInTheDocument();
  await expect.element(page.getByRole('button', { name: 'Retry' })).toBeVisible();
  expect(sessionActions).toEqual([]);
});

it('opens session jobs from a cross-node recovery alert', async () => {
  await openSavedSession();
  emitSession({
    type: 'environment_changed',
    state: {
      status: 'action_required',
      code: 'EXECUTION_ON_OTHER_NODE',
      message:
        'The execution belongs to a different cluster node. Check Jobs. Retry uses the configured SSH alias to reconnect to the original execution.',
    },
  });

  const alert = page.getByRole('alert');
  await expect.element(alert.getByRole('button', { name: 'Retry' })).toBeVisible();
  await alert.getByRole('button', { name: 'Open Jobs' }).click();

  await expect.element(page.getByRole('heading', { name: 'Background Jobs' })).toBeVisible();
  expect(bridge.invoke).toHaveBeenCalledWith('jobs_list', {
    server: server.name,
    state: undefined,
    thread: opened.session.id,
  });
});

it('blocks duplicate footer actions while pending and reports errors without changing the session', async () => {
  await openSavedSession();
  let finish!: () => void;
  nextAction = () => new Promise<void>((resolve) => (finish = resolve));
  const footer = page.getByLabelText('Workspace status');
  const disconnect = footer.getByRole('button', { name: 'Disconnect session' });
  await disconnect.click();
  await expect.element(disconnect).toBeDisabled();
  expect(sessionActions).toEqual([{ action: 'disconnect' }]);
  finish();
  await expect.element(footer.getByRole('status')).toHaveTextContent('Manually disconnected');

  await page.getByRole('button', { name: 'Reconnect session' }).click();
  await expect.element(footer.getByRole('status')).toHaveTextContent('Ready');
  expect(sessionActions).toEqual([{ action: 'disconnect' }, { action: 'reconnect' }]);

  nextAction = () => Promise.reject(new Error('Fixture disconnect failed'));
  await page.getByRole('button', { name: 'Disconnect session' }).click();
  await expect.element(page.getByRole('alert').getByText('Fixture disconnect failed')).toBeVisible();
  await expect.element(footer.getByRole('status')).toHaveTextContent('Ready');
  await expect.element(page.getByRole('textbox', { name: 'Message Codex' })).toBeVisible();
  expect(sessionActions).toEqual([{ action: 'disconnect' }, { action: 'reconnect' }, { action: 'disconnect' }]);
});
