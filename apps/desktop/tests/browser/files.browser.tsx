import { Tooltip } from 'radix-ui';
import { useState } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import type { Entry } from '../../src/bridge/types';
import { EditorHeader } from '../../src/files/EditorHeader';
import { FileTree } from '../../src/files/FileTree';
import { MoveDialog } from '../../src/files/MoveDialog';
import type { FileTab } from '../../src/files/tabs';
import { entry } from './fixtures';
import { render } from './render';

vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: vi.fn(),
  onFileDrag: vi.fn().mockResolvedValue(() => {}),
}));
const invoke = vi.mocked(call);
const noop = () => {};
const treeKey = 'browser-fixture';

beforeEach(() => {
  invoke.mockReset();
});
afterEach(() => {
  localStorage.removeItem('file-tree:' + treeKey);
  vi.restoreAllMocks();
});

function mountTree() {
  const open = vi.fn();
  const newSession = vi.fn();
  const report = vi.fn();
  const create = vi.fn().mockResolvedValue(false);
  const rename = vi.fn();
  const remove = vi.fn();
  const upload = vi.fn();
  const download = vi.fn();
  const move = vi.fn().mockResolvedValue(undefined);
  const openWindow = vi.fn();
  render(
    <Tooltip.Provider>
      <FileTree
        context="file-lease"
        server="fixture"
        root="/project"
        cacheKey={treeKey}
        refresh={0}
        loading={false}
        error=""
        onRetry={noop}
        collapsed={false}
        onCollapsed={noop}
        onOpen={open}
        onNewSession={newSession}
        onCreate={create}
        onRename={rename}
        onMove={move}
        onRemove={remove}
        onUpload={upload}
        onDownload={download}
        onWindow={openWindow}
        onDrop={async () => {}}
        report={report}
      />
    </Tooltip.Provider>,
  );
  return { open, newSession, report, create, rename, remove, upload, download, openWindow, move };
}

it('expands and collapses a folder and opens its file by workspace-relative path', async () => {
  invoke
    .mockResolvedValueOnce({ entries: [entry('src')], truncated: false })
    .mockResolvedValueOnce({ entries: [entry('src/main.rs', false)], truncated: false });
  const { open, report } = mountTree();
  const folder = page.getByRole('treeitem', { name: 'src' });
  const file = page.getByRole('treeitem', { name: 'main.rs' });
  await expect.element(folder).toHaveAttribute('aria-expanded', 'false');
  await folder.click();
  await expect.element(folder).toHaveAttribute('aria-expanded', 'true');
  await file.click();
  expect(open).toHaveBeenCalledExactlyOnceWith('src/main.rs');
  expect(invoke).toHaveBeenCalledWith('file_list', { context: 'file-lease', path: 'src' });
  await folder.click();
  await expect.element(file).not.toBeInTheDocument();
  expect(report).not.toHaveBeenCalled();
});

it('retries a failed root listing and opens a folder session from its keyboard context menu', async () => {
  invoke
    .mockRejectedValueOnce(new Error('Listing timed out'))
    .mockResolvedValueOnce({ entries: [entry('src')], truncated: false });
  const { newSession } = mountTree();
  await expect.element(page.getByRole('alert')).toHaveTextContent('Listing timed out');
  await page.getByRole('button', { name: 'Retry', exact: true }).click();
  const folder = page.getByRole('treeitem', { name: 'src' });
  await expect.element(folder).toBeVisible();
  await folder.click();
  // The row retains focus after expansion, including when its listing is pending.
  await userEvent.keyboard('{Shift>}{F10}{/Shift}');
  await page.getByRole('menuitem', { name: 'New session' }).click();
  expect(newSession).toHaveBeenCalledExactlyOnceWith({ server: 'fixture', path: '/project/src' });
});

function mountMove(item: Entry, move = vi.fn().mockResolvedValue(undefined)) {
  const close = vi.fn();
  render(<MoveDialog context="file-lease" root="/project" entry={item} onMove={move} onClose={close} />);
  return { move, close };
}

it('skips symbolic links and disables moving a directory into itself', async () => {
  invoke
    .mockResolvedValueOnce({
      entries: [entry('src'), entry('dst'), entry('link', true, true), entry('file', false)],
      truncated: false,
    })
    .mockResolvedValueOnce({ entries: [], truncated: false });
  const item = entry('src');
  const { move, close } = mountMove(item);
  const submit = page.getByRole('button', { name: 'Move here' });
  await expect.element(submit).toBeDisabled();
  await expect.element(page.getByRole('button', { name: 'src' })).toBeDisabled();
  await expect.element(page.getByRole('button', { name: 'link' })).not.toBeInTheDocument();
  await expect.element(page.getByRole('button', { name: 'file', exact: true })).not.toBeInTheDocument();
  await page.getByRole('button', { name: 'dst' }).click();
  await submit.click();
  await expect.poll(() => close.mock.calls.length).toBe(1);
  expect(move).toHaveBeenCalledExactlyOnceWith(item, 'dst');
});

it('recovers from a failed destination listing and keeps a failed move retryable', async () => {
  invoke
    .mockRejectedValueOnce(new Error('Destination unavailable'))
    .mockResolvedValueOnce({ entries: [entry('dst')], truncated: false })
    .mockResolvedValueOnce({ entries: [], truncated: false });
  const move = vi.fn().mockRejectedValueOnce(new Error('Destination is read-only')).mockResolvedValueOnce(undefined);
  const { close } = mountMove(entry('notes.md', false), move);
  await expect.element(page.getByRole('alert')).toHaveTextContent('Destination unavailable');
  await page.getByRole('button', { name: 'Retry' }).click();
  await page.getByRole('button', { name: 'dst' }).click();
  const submit = page.getByRole('button', { name: 'Move here' });
  await submit.click();
  await expect.element(page.getByRole('alert')).toHaveTextContent('Destination is read-only');
  expect(close).not.toHaveBeenCalled();
  await submit.click();
  await expect.poll(() => close.mock.calls.length).toBe(1);
  expect(move).toHaveBeenCalledTimes(2);
});

it('switches editor tabs and enables saving only for the modified active file', async () => {
  const first: FileTab = {
    key: 'original',
    context: 'file-lease',
    root: '/project',
    server: 'fixture',
    path: 'original.md',
    status: 'ready',
    revision: 'one',
    saving: false,
    original: 'original',
    text: 'original',
  };
  const second: FileTab = { ...first, key: 'updated', path: 'updated.md', text: 'revised' };
  const save = vi.fn();
  const close = vi.fn();
  function Fixture() {
    const [active, setActive] = useState(first);
    return (
      <Tooltip.Provider>
        <EditorHeader
          tabs={[first, second]}
          active={active}
          diff={null}
          onSelect={(key) => setActive(key === first.key ? first : second)}
          onClose={close}
          onSave={save}
          onHide={noop}
          onCloseDiff={noop}
        />
      </Tooltip.Provider>
    );
  }
  render(<Fixture />);
  const button = page.getByRole('button', { name: /^Save file/ });
  await expect.element(button).toBeDisabled();
  await page.getByRole('tab', { name: 'updated.md' }).click();
  await expect.element(page.getByRole('tab', { name: 'updated.md' })).toHaveAttribute('aria-selected', 'true');
  await button.click();
  expect(save).toHaveBeenCalledExactlyOnceWith('updated');
  await page.getByRole('button', { name: 'Close updated.md' }).click();
  expect(close).toHaveBeenCalledExactlyOnceWith('updated');
});

it('routes file and directory creation and refreshes the selected root', async () => {
  invoke.mockResolvedValue({ entries: [], truncated: false });
  const { create } = mountTree();
  await page.getByRole('button', { name: 'New file', exact: true }).click();
  await page.getByRole('button', { name: 'New folder', exact: true }).click();
  expect(create.mock.calls).toEqual([
    [false, ''],
    [true, ''],
  ]);
  await page.getByRole('button', { name: 'Refresh files' }).click();
  expect(invoke.mock.calls.filter(([name]) => name === 'file_list')).toEqual([
    ['file_list', { context: 'file-lease', path: '' }],
    ['file_list', { context: 'file-lease', path: '' }],
  ]);
});

it('routes file row actions and copies only fixture paths to a mocked clipboard', async () => {
  const item = entry('sample.txt', false);
  invoke.mockResolvedValue({ entries: [item], truncated: false });
  const clipboard = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue(undefined);
  const { rename, remove, upload, download, openWindow } = mountTree();
  const file = page.getByRole('treeitem', { name: item.name });
  const choose = async (name: string) => {
    await file.click({ button: 'right' });
    await page.getByRole('menuitem', { name, exact: true }).click();
  };
  await choose('Copy path');
  await choose('Copy relative path');
  await choose('Download…');
  await choose('Upload files…');
  await choose('Rename…');
  await choose('Delete…');
  await choose('Open in New Window');
  expect(clipboard.mock.calls).toEqual([['/project/sample.txt'], ['sample.txt']]);
  expect(download).toHaveBeenCalledExactlyOnceWith(item.path);
  expect(upload).toHaveBeenCalledExactlyOnceWith('', false);
  expect(rename).toHaveBeenCalledExactlyOnceWith(item);
  expect(remove).toHaveBeenCalledExactlyOnceWith(item);
  expect(openWindow).toHaveBeenCalledExactlyOnceWith(item.path);
});

it('stops the download action for a symbolic link', async () => {
  const item = entry('linked.txt', false, true);
  invoke.mockResolvedValue({ entries: [item], truncated: false });
  const { download } = mountTree();
  await page.getByRole('treeitem', { name: item.name }).click({ button: 'right' });
  await expect.element(page.getByRole('menuitem', { name: 'Download…' })).toHaveAttribute('aria-disabled', 'true');
  expect(download).not.toHaveBeenCalled();
});

it('moves a dragged fixture file into a folder and rejects dropping a directory onto itself', async () => {
  const file = entry('sample.txt', false);
  const folder = entry('destination');
  invoke.mockResolvedValue({ entries: [file, folder], truncated: false });
  const { move } = mountTree();
  const from = page.getByRole('treeitem', { name: file.name });
  const to = page.getByRole('treeitem', { name: folder.name });
  await expect.element(from).toBeVisible();
  const drag = (target: Element, type: string, dataTransfer: DataTransfer) => {
    target.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer }));
  };
  const data = new DataTransfer();
  drag(from.element(), 'dragstart', data);
  drag(to.element(), 'dragover', data);
  await expect.element(page.getByRole('status')).toHaveTextContent('Move to destination');
  drag(to.element(), 'drop', data);
  expect(move).toHaveBeenCalledExactlyOnceWith(file, folder.path);
  const invalid = new DataTransfer();
  drag(to.element(), 'dragstart', invalid);
  drag(to.element(), 'dragover', invalid);
  await expect.element(page.getByRole('status')).not.toBeInTheDocument();
  drag(to.element(), 'drop', invalid);
  expect(move).toHaveBeenCalledOnce();
});
