import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import App from '../../src/app/App';
import type { Commands } from '../../src/bridge/commands';
import type { FileContext, GitDiffPage, GitStatusReport } from '../../src/bridge/files';
import { defaultAppPreferences } from '../../src/bridge/preferences';
import type { AppEvent } from '../../src/bridge/types';
import { gitRepositoryChoicesKey, legacyGitRepositoryKey } from '../../src/files/gitRepositories';
import { catalog, emptyHostCatalog, opened, preferences, update, workspace } from './app-fixture';
import { entry, server } from './fixtures';
import { render } from './render';
import '../../src/styles/chat.css';
import '../../src/styles/composer.css';
import '../../src/styles/controls.css';
import '../../src/styles/editor.css';
import '../../src/styles/files.css';
import '../../src/styles/navigation.css';
import '../../src/styles/session-status.css';
import '../../src/styles/theme.css';

const bridge = vi.hoisted(() => ({
  invoke: vi.fn(),
  listeners: new Set<(event: AppEvent) => void>(),
}));
vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: bridge.invoke,
  attach: async () => null,
  listen: (listener: (event: AppEvent) => void) => {
    bridge.listeners.add(listener);
    return () => bridge.listeners.delete(listener);
  },
  watchFullscreen: () => () => {},
  onFileDrag: async () => () => {},
}));

const clearStorage = () => {
  localStorage.removeItem(gitRepositoryChoicesKey);
  localStorage.removeItem(legacyGitRepositoryKey);
};
beforeEach(() => {
  clearStorage();
  bridge.invoke.mockReset();
});
afterEach(clearStorage);

it('chooses a nested Git repository and compares staged, unstaged, and untracked files without leaving the session', async () => {
  const nested = `${workspace.path}/nested`;
  const other = `${workspace.path}/other`;
  const available: GitStatusReport = {
    available: true,
    branch: 'topic',
    truncated: false,
    entries: [
      { path: 'both.txt', status: 'MM', staged: true, unstaged: true },
      { path: 'unstaged.txt', status: ' M', staged: false, unstaged: true },
      { path: 'untracked.txt', status: '??', staged: false, unstaged: true },
    ],
  };
  const patch = (text: string): GitDiffPage => ({ diff: text, next_cursor: null, truncated: false });
  let resolveDiff!: (value: GitDiffPage) => void;
  let resolveContext!: (value: FileContext) => void;
  const pendingDiff = new Promise<GitDiffPage>((resolve) => {
    resolveDiff = resolve;
  });
  const pendingContext = new Promise<FileContext>((resolve) => {
    resolveContext = resolve;
  });
  bridge.invoke.mockImplementation(async (command: keyof Commands, args) => {
    switch (command) {
      case 'app_preferences':
        return defaultAppPreferences;
      case 'preferences':
        return args?.value ?? preferences;
      case 'catalog':
        return catalog;
      case 'update_status':
        return update;
      case 'session_open':
        return opened;
      case 'session_history':
        return { session: opened.session, turns: [], next_cursor: null };
      case 'session_status':
        return opened.snapshot;
      case 'workspace_open':
        return { id: 'workspace-parent', server: server.name, path: workspace.path };
      case 'host_catalog':
        return emptyHostCatalog;
      case 'file_list':
        return { entries: [], truncated: false };
      case 'file_find':
        return { paths: ['parent.txt'], next_cursor: null, truncated: false };
      case 'file_read':
        return { path: args.path, text: 'parent text', revision: 'p1' };
      case 'transfer_list':
        return [];
      case 'session_stream_ready':
      case 'session_ack':
      case 'file_context_close':
      case 'cancel_operation':
      case 'workspace_close':
        return undefined;
      case 'directory_open':
        return 'picker-lease';
      case 'directory_close':
        return undefined;
      case 'directory_browse':
        return { entries: args.path === workspace.path ? [entry('nested'), entry('other')] : [], truncated: false };
      case 'file_context_open':
        if (args.path === nested) return { id: 'nested-git', server: server.name, path: nested, kind: 'server' };
        if (args.path === other) return pendingContext;
        break;
      case 'file_git_status':
        return args.context === 'nested-git'
          ? available
          : { available: false, branch: null, entries: [], truncated: false };
      case 'file_git_diff':
        if (args.path === 'untracked.txt')
          return patch('--- /dev/null\n+++ b/untracked.txt\n@@ -0,0 +1 @@\n+new contents\n');
        if (args.path === 'unstaged.txt') return pendingDiff;
        return patch(args.staged ? '@@ -1 +1 @@\n-baseline\n+index\n' : '@@ -1 +1 @@\n-index\n+working\n');
    }
    throw new Error('Unexpected bridge command: ' + command);
  });
  await page.viewport(1280, 780);
  render(
    <div style={{ height: '100vh' }}>
      <App />
    </div>,
  );
  await page.getByRole('treeitem', { name: /^Saved fixture session/ }).click();
  const currentSession = () =>
    document.querySelector('footer[aria-label="Workspace status"]')?.getAttribute('data-session-id');
  await expect.poll(currentSession).toBe(opened.session.id);
  await page.getByRole('button', { name: 'Workspace Git Changes' }).click();
  const panel = page.getByRole('region', { name: 'Workspace Git Changes' });
  await expect.element(panel.getByText('Git is unavailable for this directory.')).toBeVisible();
  const activeWorkspace = panel.getByText(`Active workspace · ${server.name} · ${workspace.path}`, { exact: true });
  const override = panel.getByText('Git repository override', { exact: true });
  const reset = panel.getByRole('button', { name: 'Use active workspace' });
  await expect.element(activeWorkspace).toBeVisible();
  await expect.element(override).not.toBeInTheDocument();
  const choose = async () => {
    await panel.getByRole('button', { name: 'Choose Git repository' }).click();
    return page.getByRole('dialog', { name: 'Choose Git repository · fixture' });
  };
  let picker = await choose();
  await expect.element(picker.getByPlaceholder('/workspace/project')).toHaveValue(workspace.path);
  await picker.getByRole('button', { name: 'Browse' }).click();
  await picker.getByRole('button', { name: 'nested' }).click();
  await picker.getByRole('button', { name: 'Use this repository' }).click();
  await expect.element(panel.getByText('topic', { exact: true })).toBeVisible();
  await expect.element(activeWorkspace).toBeVisible();
  await expect.element(override).toBeVisible();
  await expect.element(panel.getByText(`${server.name} · ${nested}`, { exact: true })).toBeVisible();
  const staged = panel.getByRole('region', { name: 'Staged', exact: true });
  const working = panel.getByRole('region', { name: 'Working tree', exact: true });
  const untracked = panel.getByRole('region', { name: 'Untracked', exact: true });
  const patchView = page.getByRole('region', { name: 'File changes' });
  await expect.element(working.getByRole('button', { name: 'M unstaged.txt' })).toBeVisible();
  await expect.element(working.getByText('untracked.txt')).not.toBeInTheDocument();
  await expect.element(staged.getByText('untracked.txt')).not.toBeInTheDocument();
  await staged.getByRole('button', { name: 'MM both.txt' }).click();
  await expect.element(patchView.getByText('+index')).toBeVisible();
  await working.getByRole('button', { name: 'MM both.txt' }).click();
  await expect.element(patchView.getByText('+working')).toBeVisible();
  await untracked.getByRole('button', { name: '?? untracked.txt' }).click();
  await expect.element(patchView.getByText('+new contents')).toBeVisible();
  await expect.element(patchView.getByText('Git Changes', { exact: true })).toBeVisible();
  await page.screenshot({
    path: '../../../../.artifacts/test/desktop-browser/reports/attachments/git-sidebar-nested-untracked.png',
  });
  expect(bridge.invoke).toHaveBeenCalledWith('file_git_diff', {
    context: 'nested-git',
    path: 'untracked.txt',
    staged: false,
    cursor: undefined,
  });
  await expect.poll(currentSession).toBe(opened.session.id);
  expect(bridge.invoke.mock.calls.filter(([command]) => command === 'session_open')).toHaveLength(1);
  expect(bridge.invoke.mock.calls.filter(([command]) => command === 'workspace_open')).toHaveLength(1);

  const editorToggle = page.getByRole('button', { name: 'Hide Git diff' });
  const editor = page.getByRole('region', { name: 'File editor' });
  await expect.element(editor).not.toBeInTheDocument();
  await editorToggle.click();
  await expect.element(patchView).not.toBeInTheDocument();
  await expect.element(page.getByRole('button', { name: 'Open a file to show the editor' })).toBeDisabled();

  await page.getByRole('button', { name: /^Quick Open/ }).click();
  const quickOpen = page.getByRole('dialog', { name: 'Quick Open' });
  await quickOpen.getByRole('textbox', { name: 'File name or path' }).fill('parent');
  await quickOpen.getByRole('button', { name: 'parent.txt' }).click();
  await expect.element(editor.getByRole('tab', { name: 'parent.txt' })).toBeVisible();
  await untracked.getByRole('button', { name: '?? untracked.txt' }).click();
  await expect.element(patchView.getByText('+new contents')).toBeVisible();
  await editorToggle.click();
  await expect.element(patchView).not.toBeInTheDocument();
  await expect.element(editor.getByRole('tab', { name: 'parent.txt' })).toBeVisible();
  await expect.element(page.getByRole('button', { name: 'Toggle editor' })).toBeEnabled();
  await untracked.getByRole('button', { name: '?? untracked.txt' }).click();
  await expect.element(patchView.getByText('+new contents')).toBeVisible();

  await panel.getByRole('button', { name: 'Refresh Git status' }).click();
  await expect.element(patchView).not.toBeInTheDocument();
  await working.getByRole('button', { name: 'M unstaged.txt' }).click();
  await expect.element(page.getByText('Loading Git diff…')).toBeVisible();
  picker = await choose();
  await picker.getByPlaceholder('/workspace/project').fill(other);
  await picker.getByRole('button', { name: 'Use this repository' }).click();
  await expect
    .poll(() =>
      bridge.invoke.mock.calls.find(([command, args]) => command === 'file_context_open' && args.path === other),
    )
    .toBeDefined();
  await expect
    .poll(() =>
      bridge.invoke.mock.calls.find(([command, args]) => command === 'file_context_close' && args.id === 'nested-git'),
    )
    .toBeDefined();
  resolveDiff(patch('@@ -1 +1 @@\n-before\n+late patch\n'));
  await expect.element(patchView).not.toBeInTheDocument();
  await panel.getByRole('button', { name: 'Close Git changes' }).click();
  resolveContext({ id: 'late-git', server: server.name, path: other, kind: 'server' });
  await expect
    .poll(() =>
      bridge.invoke.mock.calls.find(([command, args]) => command === 'file_context_close' && args.id === 'late-git'),
    )
    .toBeDefined();
  await expect.element(panel).not.toBeInTheDocument();
  await page.getByRole('button', { name: 'Workspace Git Changes' }).click();
  await expect.element(panel.getByText(`${server.name} · ${other}`, { exact: true })).toBeVisible();
  await reset.click();
  await expect.element(panel.getByText('Git is unavailable for this directory.')).toBeVisible();
  await expect.element(activeWorkspace).toBeVisible();
  await expect.element(override).not.toBeInTheDocument();
  await expect.element(reset).not.toBeInTheDocument();
  expect(localStorage.getItem(gitRepositoryChoicesKey)).toBe('{}');
  await expect.poll(currentSession).toBe(opened.session.id);
});

it('confirms a legacy repo, opens files on its host, and isolates the remembered choice by directory origin', async () => {
  const mirror = { id: 'mirror-id', name: 'mirror', endpoint: { ...server.endpoint, host: 'mirror.invalid' } };
  const mirrorWorkspace = { ...workspace, server_id: mirror.id, server: mirror.name };
  const session = (id: string, title: string, location = workspace) => ({
    server_id: location.server_id,
    server: location.server,
    session: { ...opened.session, id, title, cwd: location.path },
  });
  let saved = {
    ...catalog,
    servers: [server, mirror],
    workspaces: [workspace, mirrorWorkspace],
    sessions: [
      ...catalog.sessions,
      session('another-session', 'Another fixture session'),
      session('mirror-session', 'Mirror fixture session', mirrorWorkspace),
    ],
  };
  const sharedPath = workspace.path;
  localStorage.setItem(legacyGitRepositoryKey, JSON.stringify({ server: mirror.name, path: sharedPath }));
  const patches = ['@@ -1 +1 @@\n-before first\n+mirror first\n', '@@ -3 +3 @@\n-before second\n+mirror second\n'];
  const report = (branch: string): GitStatusReport => ({
    available: true,
    branch,
    truncated: false,
    entries: [
      { path: 'overlap.txt', status: ' M', staged: false, unstaged: true },
      { path: 'deleted.txt', status: ' D', staged: false, unstaged: true },
    ],
  });
  bridge.invoke.mockImplementation(async (command: keyof Commands, args) => {
    switch (command) {
      case 'app_preferences':
        return defaultAppPreferences;
      case 'preferences':
        return args?.value ?? preferences;
      case 'catalog':
        return saved;
      case 'update_status':
        return update;
      case 'session_open': {
        const result = saved.sessions.find((item) => item.session.id === args.input.resume);
        return { ...opened, stream_id: args.input.resume, session: result?.session };
      }
      case 'session_history':
        return {
          session: saved.sessions.find((item) => item.session.id === args.id)?.session,
          turns: [],
          next_cursor: null,
        };
      case 'session_status':
        return opened.snapshot;
      case 'workspace_open':
        return { id: `workspace-${args.server}`, server: args.server, path: sharedPath };
      case 'host_catalog':
        return emptyHostCatalog;
      case 'file_list':
        return { entries: [], truncated: false };
      case 'transfer_list':
        return [];
      case 'session_stream_ready':
      case 'session_ack':
      case 'file_context_close':
      case 'cancel_operation':
      case 'workspace_close':
        return undefined;
      case 'file_context_open':
        return { id: 'repo-mirror', server: args.server, path: args.path, kind: 'server' };
      case 'file_git_status':
        return report(args.context);
      case 'file_git_diff':
        return args.cursor === undefined
          ? { diff: patches[0], next_cursor: 51, truncated: true }
          : { diff: patches[1], next_cursor: null, truncated: false };
      case 'new_window':
        return 'new-file-window';
    }
    throw new Error('Unexpected bridge command: ' + command);
  });
  await page.viewport(1040, 720);
  render(<App />);
  const panel = page.getByRole('region', { name: 'Workspace Git Changes' });
  const selectSession = async (name: string, id: string) => {
    await page.getByRole('treeitem', { name: new RegExp(`^${name}`) }).click();
    await expect
      .poll(() => document.querySelector('footer[aria-label="Workspace status"]')?.getAttribute('data-session-id'))
      .toBe(id);
  };
  const openGit = () => page.getByRole('button', { name: 'Workspace Git Changes' }).click();
  const closeGit = () => panel.getByRole('button', { name: 'Close Git changes' }).click();
  const choose = async (name: string) => {
    await panel.getByRole('button', { name: 'Choose Git repository' }).click();
    return page.getByRole('dialog', { name: `Choose Git repository · ${name}` });
  };
  await selectSession('Saved fixture session', opened.session.id);
  await openGit();
  await expect.element(panel.getByText('workspace-fixture', { exact: true })).toBeVisible();
  expect(bridge.invoke.mock.calls.some(([command]) => command === 'file_context_open')).toBe(false);
  let picker = await choose(mirror.name);
  await expect.element(picker.getByPlaceholder('/workspace/project')).toHaveValue(sharedPath);
  await picker.getByRole('button', { name: 'Cancel' }).click();
  expect(bridge.invoke.mock.calls.some(([command]) => command === 'file_context_open')).toBe(false);

  picker = await choose(mirror.name);
  await picker.getByRole('combobox', { name: 'Repository server' }).selectOptions(server.id);
  picker = page.getByRole('dialog', { name: `Choose Git repository · ${server.name}` });
  await picker.getByRole('combobox', { name: 'Repository server' }).selectOptions(mirror.id);
  picker = page.getByRole('dialog', { name: `Choose Git repository · ${mirror.name}` });
  await picker.getByRole('button', { name: sharedPath, exact: true }).click();
  await picker.getByRole('button', { name: 'Use this repository' }).click();
  await expect.element(panel.getByText('repo-mirror', { exact: true })).toBeVisible();
  expect(bridge.invoke).toHaveBeenCalledWith('file_context_open', {
    operationId: expect.any(String),
    server: mirror.name,
    path: sharedPath,
  });
  expect(localStorage.getItem(legacyGitRepositoryKey)).toBeNull();

  const patch = page.getByRole('region', { name: 'Git diff' });
  const file = panel.getByRole('button', { name: 'M overlap.txt' });
  await panel.getByRole('button', { name: 'D deleted.txt' }).click();
  await expect.element(patch.getByText('+mirror first')).toBeVisible();
  await expect.element(patch.getByRole('button', { name: 'Open file in new window' })).not.toBeInTheDocument();
  await file.click();
  await expect.element(patch.getByText('+mirror first')).toBeVisible();
  await patch.getByRole('button', { name: 'Load more diff' }).click();
  await expect.element(patch.getByText('+mirror second')).toBeVisible();
  expect(bridge.invoke).toHaveBeenCalledWith('file_git_diff', {
    context: 'repo-mirror',
    path: 'overlap.txt',
    staged: false,
    cursor: 51,
  });
  await patch.getByRole('button', { name: 'Open file in new window' }).click();
  expect(bridge.invoke).toHaveBeenCalledWith('new_window', {
    target: {
      kind: 'file',
      context: 'repo-mirror',
      transfer: expect.any(String),
      document: { kind: 'preview', server: mirror.name, root: sharedPath, path: 'overlap.txt' },
    },
  });
  expect(bridge.invoke.mock.calls.filter(([command]) => command === 'session_open')).toHaveLength(1);

  await closeGit();
  await selectSession('Another fixture session', 'another-session');
  await openGit();
  await expect.element(panel.getByText('repo-mirror', { exact: true })).toBeVisible();
  await expect.element(patch).not.toBeInTheDocument();
  await closeGit();
  await selectSession('Mirror fixture session', 'mirror-session');
  await openGit();
  await expect.element(panel.getByText('workspace-mirror', { exact: true })).toBeVisible();
  await expect.element(patch).not.toBeInTheDocument();

  await closeGit();
  await selectSession('Another fixture session', 'another-session');
  await openGit();
  await file.click();
  await expect.element(patch.getByText('+mirror first')).toBeVisible();
  saved = {
    ...saved,
    servers: [server],
    workspaces: [workspace],
    sessions: saved.sessions.filter((entry) => entry.server_id === server.id),
  };
  for (const listener of bridge.listeners) {
    listener({
      kind: 'server_invalidated',
      server_id: mirror.id,
      server: mirror.name,
      next_name: null,
      endpoint_changed: true,
    });
    listener({ kind: 'catalog_changed' });
  }
  await expect.element(patch).not.toBeInTheDocument();
  await expect.element(panel.getByText('workspace-fixture', { exact: true })).toBeVisible();
  expect(localStorage.getItem(gitRepositoryChoicesKey)).toBe('{}');
});
