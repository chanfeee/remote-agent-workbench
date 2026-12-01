import { Tooltip } from 'radix-ui';
import { useState } from 'react';
import { beforeEach, expect, it, onTestFinished, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { EditorArea } from '../../src/app/ResourcePanels';
import { call } from '../../src/bridge/client';
import type { FileContext, GitStatusReport } from '../../src/bridge/files';
import type { ToolItem } from '../../src/bridge/types';
import { ToolMessage } from '../../src/chat/ToolMessage';
import { FileTree } from '../../src/files/FileTree';
import { useFileActions } from '../../src/files/useFileActions';
import { useFiles } from '../../src/files/useFiles';
import { WorkspaceTools } from '../../src/files/WorkspaceTools';
import { useDialog } from '../../src/ui/useDialog';
import { preferences } from './app-fixture';
import { entry } from './fixtures';
import { render } from './render';
import '../../src/styles/editor.css';

vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: vi.fn(),
  onFileDrag: vi.fn().mockResolvedValue(() => {}),
}));
const invoke = vi.mocked(call);
const context: FileContext = { kind: 'workspace', id: 'workspace-tools', server: 'fixture', path: '/project' };
const noop = () => {};

beforeEach(() => {
  invoke.mockReset();
});

function mountTools() {
  const open = vi.fn();
  render(
    <Tooltip.Provider>
      <WorkspaceTools context={context} onOpen={open} />
    </Tooltip.Provider>,
  );
  return open;
}

it('finds files by name through Quick Open and opens the chosen path', async () => {
  const path = 'src/main.rs';
  invoke.mockResolvedValue({ paths: [path], next_cursor: null, truncated: false });
  const open = mountTools();
  await page.getByRole('button', { name: /^Quick Open/ }).click();
  const dialog = page.getByRole('dialog', { name: 'Quick Open' });
  await dialog.getByRole('textbox', { name: 'File name or path' }).fill('main');
  const result = dialog.getByRole('button', { name: path });
  await expect.element(result).toBeVisible();
  expect(invoke).toHaveBeenLastCalledWith('file_find', { context: context.id, query: 'main', cursor: undefined });
  await result.click();
  expect(open).toHaveBeenCalledExactlyOnceWith(context, path);
  await expect.element(dialog).not.toBeInTheDocument();
});

it('opens Workspace Search from the shortcut and sends the query, glob and case filter', async () => {
  const path = 'src/main.rs';
  invoke.mockResolvedValue({
    matches: [{ path, line: 7, column: 4, text: 'let Needle = 1;' }],
    next_cursor: null,
    truncated: false,
  });
  const open = mountTools();
  await expect.element(page.getByRole('button', { name: /^Workspace Search/ })).toBeVisible();
  await userEvent.keyboard('{Meta>}{Shift>}F{/Shift}{/Meta}');
  const dialog = page.getByRole('dialog', { name: 'Workspace Search' });
  await dialog.getByRole('textbox', { name: 'File glob' }).fill('*.rs');
  await dialog.getByRole('checkbox', { name: 'Match case' }).click();
  await dialog.getByRole('textbox', { name: 'Search text' }).fill('Needle');
  const result = dialog.getByRole('button', { name: /src\/main\.rs:7:4/ });
  await expect.element(result.getByText('let Needle = 1;', { exact: true })).toBeVisible();
  expect(invoke).toHaveBeenLastCalledWith('file_search', {
    context: context.id,
    query: 'Needle',
    glob: '*.rs',
    caseSensitive: true,
    cursor: undefined,
  });
  await result.click();
  expect(open).toHaveBeenCalledExactlyOnceWith(context, path);
  await expect.element(dialog).not.toBeInTheDocument();
});

it('shows branch, staged and working changes and opens only files that still exist', async () => {
  const status: GitStatusReport = {
    available: true,
    branch: 'feature/fixture',
    truncated: false,
    entries: [
      { path: 'staged.txt', status: 'M ', staged: true, unstaged: false },
      { path: 'modified.txt', status: ' M', staged: false, unstaged: true },
      { path: 'removed.txt', status: ' D', staged: false, unstaged: true },
      { path: 'untracked.txt', status: '??', staged: false, unstaged: true },
    ],
  };
  invoke.mockImplementation(async (command) => {
    if (command === 'file_git_status') return status;
    if (command === 'file_git_diff')
      return {
        diff: '--- a/modified.txt\n+++ b/modified.txt\n@@ -1 +1 @@\n-before\n+after\n',
        next_cursor: null,
        truncated: false,
      };
    throw new Error(`Unexpected command: ${command}`);
  });
  const open = mountTools();
  const showChanges = page.getByRole('button', { name: 'Workspace Git Changes' });
  await showChanges.click();
  const dialog = page.getByRole('dialog', { name: 'Workspace Git Changes' });
  await expect.element(dialog.getByText('feature/fixture')).toBeVisible();
  expect(invoke).toHaveBeenCalledExactlyOnceWith('file_git_status', { context: context.id });
  await expect.element(dialog.getByRole('heading', { name: 'Staged' })).toBeVisible();
  await expect.element(dialog.getByRole('heading', { name: 'Working tree' })).toBeVisible();
  const patch = dialog.getByRole('region', { name: 'File changes' });
  const openFile = dialog.getByRole('button', { name: 'Open file', exact: true });

  await dialog.getByRole('button', { name: 'M staged.txt' }).click();
  await expect.element(patch.getByText('+after')).toBeVisible();
  expect(invoke).toHaveBeenLastCalledWith('file_git_diff', {
    context: context.id,
    path: 'staged.txt',
    staged: true,
    cursor: undefined,
  });
  await expect.element(openFile).toBeVisible();

  await dialog.getByRole('button', { name: 'D removed.txt' }).click();
  await expect.element(openFile).not.toBeInTheDocument();
  await dialog.getByRole('button', { name: 'M modified.txt' }).click();
  await expect.element(patch.getByText('+after')).toBeVisible();
  expect(invoke).toHaveBeenLastCalledWith('file_git_diff', {
    context: context.id,
    path: 'modified.txt',
    staged: false,
    cursor: undefined,
  });
  await openFile.click();
  expect(open).toHaveBeenCalledExactlyOnceWith(context, 'modified.txt');
  await expect.element(dialog).not.toBeInTheDocument();

  await showChanges.click();
  await dialog.getByRole('button', { name: '?? untracked.txt' }).click();
  expect(open).toHaveBeenNthCalledWith(2, context, 'untracked.txt');
  expect(invoke).toHaveBeenLastCalledWith('file_git_status', { context: context.id });
  await expect.element(dialog).not.toBeInTheDocument();
});

it('opens an Agent fileChange in the sidebar without Git metadata', async () => {
  const changes = [
    { path: '/workspace/native-created.txt', diff: 'plain text created by apply_patch\n' },
    { path: '/workspace/native-existing.txt', diff: '@@ -1 +1 @@\n-before line\n+after line\n' },
  ];
  const tool: ToolItem = {
    id: 'agent-change',
    kind: 'fileChange',
    title: 'File changes · 2 files',
    status: 'completed',
    output: '',
    changes,
  };
  function Fixture() {
    const files = useFiles();
    return (
      <div style={{ display: 'flex', height: 450 }}>
        <Tooltip.Provider>
          <EditorArea
            app={{
              preferences: { ...preferences, editor_visible: true, editor_width: 560 },
              report: noop,
              changePreferences: noop,
              dark: false,
              setError: noop,
            }}
            nav={{ fileContext: context, workspace: context, target: context, serverHome: null }}
            files={files}
            fileActions={{ save: async () => {}, close: async () => true }}
          />
          <ToolMessage
            tool={tool}
            report={noop}
            onDiff={(change) => files.setDiff({ ...change, workspace: context.id })}
          />
        </Tooltip.Provider>
      </div>
    );
  }
  render(<Fixture />);
  await expect.element(page.getByRole('button', { name: /^File changes · 2 files/ })).not.toBeInTheDocument();
  await page.getByRole('button', { name: '/workspace/native-created.txt' }).click();
  const editor = page.getByRole('region', { name: 'File editor' });
  await expect.element(editor.getByText('Agent changes', { exact: true })).toBeVisible();
  const diff = editor.getByRole('region', { name: 'File changes' });
  await expect.element(diff).toMatchTextContent('plain text created by apply_patch');
  await expect.element(diff.getByText('plain text created by apply_patch', { exact: true })).toHaveClass('change-raw');
  await page.getByRole('button', { name: '/workspace/native-existing.txt' }).click();
  await expect.element(diff).toMatchTextContent('−before line');
  await expect.element(diff).toMatchTextContent('+after line');
  expect(invoke).not.toHaveBeenCalled();
});

it('labels command-created file diffs by their workspace snapshot source', async () => {
  const tool: ToolItem = {
    id: 'shell-command-change',
    kind: 'commandExecution',
    title: "printf 'created\\n' > created.txt",
    status: 'completed',
    output: '',
    changes: [{ path: '/project/created.txt', diff: '--- /dev/null\n+++ b/created.txt\n@@ -0,0 +1 @@\n+created\n' }],
  };
  function Fixture() {
    const files = useFiles();
    return (
      <div style={{ display: 'flex', height: 450 }}>
        <Tooltip.Provider>
          <EditorArea
            app={{
              preferences: { ...preferences, editor_visible: true, editor_width: 560 },
              report: noop,
              changePreferences: noop,
              dark: false,
              setError: noop,
            }}
            nav={{ fileContext: context, workspace: context, target: context, serverHome: null }}
            files={files}
            fileActions={{ save: async () => {}, close: async () => true }}
          />
          <ToolMessage
            tool={tool}
            report={noop}
            onDiff={(change) => files.setDiff({ ...change, workspace: context.id })}
          />
        </Tooltip.Provider>
      </div>
    );
  }
  render(<Fixture />);
  const label = page.getByText('Workspace changes during command', { exact: true });
  await expect.element(label).toBeVisible();
  await page.getByRole('button', { name: '/project/created.txt' }).click();
  const editor = page.getByRole('region', { name: 'File editor' });
  await expect.element(editor.getByText('Workspace changes during command', { exact: true })).toBeVisible();
  const diff = editor.getByRole('region', { name: 'File changes' });
  await expect.element(diff.getByText('+created')).toBeVisible();
  expect(invoke).not.toHaveBeenCalled();
});

function mountFileWorkspace() {
  const report = vi.fn();
  onTestFinished(() => localStorage.removeItem('file-tree:' + context.id));
  function Fixture() {
    const files = useFiles();
    const dialog = useDialog();
    const [refresh, setRefresh] = useState(0);
    const actions = useFileActions(context, files, dialog.ask, noop, () => setRefresh((value) => value + 1));
    return (
      <div style={{ display: 'flex', height: 450 }}>
        <Tooltip.Provider>
          <FileTree
            context={context.id}
            server={context.server}
            root={context.path}
            cacheKey={context.id}
            refresh={refresh}
            loading={false}
            error=""
            onRetry={noop}
            collapsed={false}
            onCollapsed={noop}
            onOpen={(path) => void files.open(context.id, path, context.server, context.path).catch(report)}
            onNewSession={noop}
            onCreate={actions.create}
            onRename={(item) => void actions.change(item, false).catch(report)}
            onMove={actions.move}
            onRemove={(item) => void actions.change(item, true).catch(report)}
            onUpload={noop}
            onDownload={noop}
            onDrop={async () => {}}
            report={report}
          />
          <EditorArea
            app={{
              preferences: { ...preferences, editor_visible: true, editor_width: 560 },
              report,
              changePreferences: noop,
              dark: false,
              setError: noop,
            }}
            nav={{ fileContext: context, workspace: context, target: context, serverHome: null }}
            files={files}
            fileActions={actions}
          />
          {dialog.dialog}
        </Tooltip.Provider>
      </div>
    );
  }
  render(<Fixture />);
  return report;
}

it('requires explicit confirmation before recursively deleting a non-empty folder', async () => {
  const folder = entry('src');
  const child = entry('src/main.rs', false);
  let removed = false;
  invoke.mockImplementation(async (command, args) => {
    if (command === 'file_list') {
      const children = args && 'path' in args && args.path === folder.path;
      return { entries: removed ? [] : children ? [child] : [folder], truncated: false };
    }
    if (command === 'file_remove_tree') {
      removed = true;
      return { removed: 2 };
    }
    throw new Error(`Unexpected command: ${command}`);
  });
  const report = mountFileWorkspace();
  const row = page.getByRole('treeitem', { name: folder.name });
  await row.click();
  await expect.element(page.getByRole('treeitem', { name: child.name })).toBeVisible();
  const requestDelete = async () => {
    await row.click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Delete…' }).click();
  };
  const dialog = page.getByRole('dialog', { name: 'Delete src?' });
  const calls = () => invoke.mock.calls.filter(([name]) => name === 'file_remove_tree' || name === 'file_change');
  await requestDelete();
  await expect
    .element(dialog)
    .toHaveAccessibleDescription('This permanently deletes the remote folder and everything inside it.');
  expect(calls()).toEqual([]);
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(dialog).not.toBeInTheDocument();
  await expect.element(row).toBeVisible();
  expect(calls()).toEqual([]);

  await requestDelete();
  await dialog.getByRole('button', { name: 'Delete folder and contents' }).click();
  await expect.element(row).not.toBeInTheDocument();
  expect(calls()).toEqual([['file_remove_tree', { context: context.id, path: folder.path }]]);
  expect(report).not.toHaveBeenCalled();
});

it('compares an external change with unsaved edits and requires confirmation to reload', async () => {
  const file = entry('notes.txt', false);
  let remote = { path: file.path, text: 'original', revision: 'r1' };
  invoke.mockImplementation(async (command) => {
    if (command === 'file_list') return { entries: [file], truncated: false };
    if (command === 'file_read') return remote;
    throw new Error(`Unexpected command: ${command}`);
  });
  const report = mountFileWorkspace();
  await page.getByRole('treeitem', { name: file.name }).click();
  const editor = page.getByRole('textbox', { name: /^Editor content/ });
  await expect.element(editor).toBeInTheDocument();
  editor.element().focus();
  await userEvent.keyboard('{End}-local');
  await expect.element(page.getByText('Unsaved changes', { exact: true })).toBeVisible();

  remote = { path: file.path, text: 'remote-content', revision: 'r2' };
  await page.getByRole('button', { name: 'Check for remote file changes' }).click();
  const changed = page.getByRole('status').filter({ hasText: 'Changed remotely' });
  await expect.element(changed).toBeVisible();
  expect(invoke).toHaveBeenLastCalledWith('file_read', { context: context.id, path: file.path });
  await changed.getByRole('button', { name: 'Compare' }).click();
  const comparison = page.getByRole('dialog', { name: 'This file changed remotely' });
  await expect.element(comparison.getByText('Remote version', { exact: true })).toBeVisible();
  await expect.element(comparison.getByText('Your edits', { exact: true })).toBeVisible();
  await expect.element(comparison).toMatchTextContent('remote-content');
  await expect.element(comparison).toMatchTextContent('original-local');
  await comparison.getByRole('button', { name: 'Close' }).click();

  const reload = changed.getByRole('button', { name: 'Reload' });
  await reload.click();
  const confirm = page.getByRole('dialog', { name: 'Reload remote version?' });
  await expect.element(confirm).toHaveAccessibleDescription('Reloading discards your unsaved edits.');
  await confirm.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(changed).toBeVisible();
  await expect.element(page.getByText('Unsaved changes', { exact: true })).toBeVisible();

  await reload.click();
  await confirm.getByRole('button', { name: 'Reload' }).click();
  await expect.element(changed).not.toBeInTheDocument();
  await expect.element(page.getByText('Saved', { exact: true })).toBeVisible();
  await expect.element(page.getByText('remote-content', { exact: true })).toBeVisible();
  expect(invoke).not.toHaveBeenCalledWith('file_write', expect.anything());
  expect(report).not.toHaveBeenCalled();
});
