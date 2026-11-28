import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import App from '../../src/app/App';
import { attach, call } from '../../src/bridge/client';
import { defaultAppPreferences } from '../../src/bridge/preferences';
import type { HistoryPage } from '../../src/bridge/types';
import { catalog, opened, preferences, settings, update, workspace } from './app-fixture';
import { render } from './render';

vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: vi.fn(),
  attach: vi.fn(),
  watchFullscreen: (update: (value: boolean) => void) => {
    update(false);
    return () => {};
  },
  onFileDrag: async () => () => {},
}));

const invoke = vi.mocked(call);
const saved = catalog.sessions[0];
const recent = {
  ...saved,
  session: { ...saved.session, id: 'recent-session', title: 'Recent baseline', updated_at: 10 },
};
const forked = {
  ...opened,
  stream_id: 'forked-stream',
  session: { ...opened.session, id: 'forked-session', title: 'Fork of fixture session' },
};
const item = { client_id: null, phase: null, sent_at: null };
const history: HistoryPage = {
  session: saved.session,
  turns: [
    {
      id: 'turn-1',
      status: 'completed',
      timing: { started_at: null, completed_at: null, duration_ms: null },
      items: [
        { ...item, id: 'question', kind: 'userMessage', text: 'How did the calibration run?' },
        { ...item, id: 'answer', kind: 'agentMessage', text: 'The **spectral residual** is small.' },
      ],
    },
  ],
  next_cursor: null,
};

beforeEach(() => {
  vi.mocked(attach).mockResolvedValue(null);
  invoke.mockReset().mockImplementation(async (command, args) => {
    switch (command) {
      case 'app_preferences':
        return defaultAppPreferences;
      case 'preferences':
        return (args && 'value' in args && args.value) || preferences;
      case 'catalog':
        return { ...catalog, sessions: [recent, saved] };
      case 'update_status':
        return update;
      case 'workspace_open':
        return { id: 'workspace', server: workspace.server, path: workspace.path };
      case 'file_context_open':
        return { id: 'files', server: workspace.server, path: workspace.path, kind: 'workspace' };
      case 'file_list':
        return { entries: [], truncated: false };
      case 'jobs_list':
        return { jobs: [], next_cursor: null };
      case 'transfer_list':
        return [];
      case 'session_defaults':
        return { settings, models: [] };
      case 'session_open':
        return opened;
      case 'session_fork':
        return forked;
      case 'session_status':
        return opened.snapshot;
      case 'session_history':
        return args && 'id' in args && args.id === forked.session.id
          ? { session: forked.session, turns: [], next_cursor: null }
          : history;
      case 'session_stream_ready':
      case 'file_context_close':
      case 'workspace_close':
        return undefined;
      default:
        throw new Error('Unexpected fixture command: ' + command);
    }
  });
});
afterEach(() => vi.restoreAllMocks());

const savedRow = () => page.getByRole('treeitem', { name: /^Saved fixture session/ });
const recentRow = () => page.getByRole('treeitem', { name: /^Recent baseline/ });

async function chooseSessionAction(name: string) {
  await savedRow().click({ button: 'right' });
  await page.getByRole('menuitem', { name, exact: true }).click();
}

it('moves pinned sessions above recent sessions and persists pinning and unpinning', async () => {
  render(<App />);
  const row = savedRow();
  await expect.element(row).toBeVisible();
  const first = page.getByRole('treeitem', { name: /^(Recent baseline|Saved fixture session)/ }).first();
  await expect.element(first).toHaveAttribute('title', recent.session.title);

  await chooseSessionAction('Pin');
  await expect.element(first).toHaveAttribute('title', saved.session.title);
  await expect.element(row.getByLabelText('Pinned session')).toBeInTheDocument();
  await expect
    .poll(() => invoke.mock.calls)
    .toContainEqual(['preferences', { value: expect.objectContaining({ pinned_sessions: [opened.session.id] }) }]);

  await chooseSessionAction('Unpin');
  await expect.element(first).toHaveAttribute('title', recent.session.title);
  await expect.element(row.getByLabelText('Pinned session')).not.toBeInTheDocument();
  await expect
    .poll(() => invoke.mock.lastCall)
    .toEqual(['preferences', { value: expect.objectContaining({ pinned_sessions: [] }) }]);
});

it('searches the sidebar by title and loaded conversation content', async () => {
  render(<App />);
  const search = page.getByRole('textbox', { name: 'Search workspaces and sessions' });
  await search.fill('recent baseline');
  await expect.element(recentRow()).toBeVisible();
  await expect.element(savedRow()).not.toBeInTheDocument();
  await search.fill('');
  await savedRow().click();
  await expect.element(page.getByText('spectral residual', { exact: true })).toBeVisible();

  await search.fill('SPECTRAL RESIDUAL');
  await expect.element(savedRow()).toBeVisible();
  await expect.element(recentRow()).not.toBeInTheDocument();
  await search.fill('no matching text');
  await expect.element(page.getByText('No matching workspaces or sessions.')).toBeVisible();
});

it('forks the open session and activates the returned conversation', async () => {
  render(<App />);
  await savedRow().click();
  await expect.element(page.getByRole('textbox', { name: 'Message Codex' })).toBeVisible();
  await chooseSessionAction('Fork session');

  expect(invoke).toHaveBeenCalledWith('session_fork', { id: saved.session.id });
  await expect
    .element(page.getByRole('treeitem', { name: /^Fork of fixture session/ }))
    .toHaveAttribute('aria-selected', 'true');
  await expect.element(savedRow()).toHaveAttribute('aria-selected', 'false');
  expect(invoke).toHaveBeenCalledWith('session_stream_ready', {
    streamId: forked.stream_id,
    epoch: forked.epoch,
    checkpointSeq: forked.checkpoint_seq,
  });
});

it('exports conversation history as a Markdown download with ordered roles', async () => {
  const objectUrl = vi.spyOn(URL, 'createObjectURL');
  const download = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
  render(<App />);
  await chooseSessionAction('Export Markdown');
  expect(invoke).toHaveBeenCalledWith('session_history', { id: saved.session.id, cursor: null });
  await expect.poll(() => download.mock.calls.length).toBe(1);
  expect(download.mock.contexts[0]).toHaveProperty('download', 'Saved fixture session.md');
  const blob = objectUrl.mock.lastCall?.[0];
  expect(blob).toBeInstanceOf(Blob);
  expect((blob as Blob).type).toBe('text/markdown;charset=utf-8');
  expect(await (blob as Blob).text()).toBe(
    [
      '# Saved fixture session',
      [
        '- Session ID: saved-session',
        '- Server: fixture',
        '- Workspace: /projects/demo',
        '- Created: 1970-01-01T00:00:01.000Z',
        '- Updated: 1970-01-01T00:00:02.000Z',
      ].join('\n'),
      '## Turn turn-1 (completed)',
      '### User',
      'How did the calibration run?',
      '### Assistant',
      'The **spectral residual** is small.\n',
    ].join('\n\n'),
  );
});
