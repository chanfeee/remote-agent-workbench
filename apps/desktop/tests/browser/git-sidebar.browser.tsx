import { expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import App from '../../src/app/App';
import type { Commands } from '../../src/bridge/commands';
import type { FileContext, GitDiffPage, GitStatusReport } from '../../src/bridge/files';
import { defaultAppPreferences } from '../../src/bridge/preferences';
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

const bridge = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: bridge.invoke,
  attach: async () => null,
  watchFullscreen: () => () => {},
  onFileDrag: async () => () => {},
}));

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
  await expect.poll(currentSession).toBe(opened.session.id);
});
