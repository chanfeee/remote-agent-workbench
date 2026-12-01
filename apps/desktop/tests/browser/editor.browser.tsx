import { Tooltip } from 'radix-ui';
import { useState, useSyncExternalStore } from 'react';
import { beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import EditorSurface from '../../src/files/EditorSurface';
import FileSurface from '../../src/files/FileSurface';
import { FileTabs, isText, type Buffer } from '../../src/files/tabs';
import { useFileActions } from '../../src/files/useFileActions';
import { useDialog } from '../../src/ui/useDialog';
import { entry } from './fixtures';
import { render } from './render';
import '../../src/styles/editor.css';

vi.mock(import('../../src/bridge/client'), async (original) => ({ ...(await original()), call: vi.fn() }));
const invoke = vi.mocked(call);
const file: Buffer = {
  context: 'editor-fixture',
  root: '/project',
  server: 'fixture',
  path: 'notes.md',
  key: 'note',
  text: '# Fixture note',
  original: '# Fixture note',
  revision: 'fixture-rev',
  saving: false,
};

beforeEach(() => {
  invoke.mockReset().mockResolvedValue(undefined);
});

it('switches Markdown display modes and previews an unsaved editor draft', async () => {
  function Fixture() {
    const [buffer, setBuffer] = useState<Buffer>({ ...file, text: '# Unsaved fixture' });
    return (
      <div style={{ width: 800, height: 470, display: 'flex' }}>
        <Tooltip.Provider>
          <FileSurface
            active={{ ...buffer, status: 'ready' }}
            dark={false}
            onSave={vi.fn()}
            onRetry={vi.fn()}
            onChange={(_, text) => setBuffer((previous) => ({ ...previous, text }))}
            onDismissConflict={vi.fn()}
            onDiscardConflict={vi.fn()}
            onMode={(_, mode) => setBuffer((previous) => ({ ...previous, mode }))}
            onPreviewView={vi.fn()}
            onOpenFile={vi.fn().mockResolvedValue(undefined)}
          />
        </Tooltip.Provider>
      </div>
    );
  }
  render(<Fixture />);
  const edit = page.getByRole('button', { name: 'Edit', exact: true });
  const preview = page.getByRole('button', { name: 'Preview', exact: true });
  const split = page.getByRole('button', { name: 'Split', exact: true });
  await expect.element(edit).toHaveAttribute('aria-pressed', 'true');
  await preview.click();
  await expect.element(page.getByRole('heading', { name: 'Unsaved fixture' })).toBeVisible();
  await split.click();
  await expect.element(split).toHaveAttribute('aria-pressed', 'true');
  await expect.element(page.getByRole('heading', { name: 'Unsaved fixture' })).toBeVisible();
  await edit.click();
  await expect.element(page.getByRole('heading', { name: 'Unsaved fixture' })).not.toBeInTheDocument();
  expect(invoke).not.toHaveBeenCalled();
});

it('marks an actual Monaco keyboard edit as unsaved', async () => {
  const { key, context, server, root, path, text, revision } = file;
  const tabs = new FileTabs(async () => ({ path, text, revision }));
  await tabs.open({ key, context, server, root, path });
  function Fixture() {
    // Use the same synchronous text updates as the workspace and detached editor.
    const [buffer] = useSyncExternalStore(tabs.subscribe, tabs.snapshot);
    if (!buffer || !isText(buffer)) return null;
    return (
      <div style={{ width: 550, height: 260, display: 'flex', flexDirection: 'column' }}>
        <EditorSurface
          active={buffer}
          dark={false}
          onSave={vi.fn()}
          onRetry={vi.fn()}
          onChange={(key, text) => tabs.update(key, { text })}
          onDismissConflict={vi.fn()}
          onDiscardConflict={vi.fn()}
        />
        <output aria-label="Editor value">{buffer.text}</output>
      </div>
    );
  }
  render(<Fixture />);
  await expect.element(page.getByText('Saved', { exact: true })).toBeVisible();
  const editor = page.getByRole('textbox', { name: /^Editor content/ });
  await expect.element(editor).toBeInTheDocument();
  editor.element().focus();
  await userEvent.keyboard('{End} updated');
  await expect.element(page.getByText('Unsaved changes', { exact: true })).toBeVisible();
  await expect.element(page.getByLabelText('Editor value')).toHaveTextContent(/^# Fixture note updated$/);
  expect(tabs.buffer(key)?.text).toBe('# Fixture note updated');
});

it('routes conflict resolution choices while preserving the local text in the comparison', async () => {
  const save = vi.fn();
  const discard = vi.fn();
  const dismiss = vi.fn();
  const active = {
    ...file,
    text: 'My unsaved edit',
    conflict: { path: file.path, text: 'Remote version', revision: 'other' },
  };
  function Fixture() {
    const [buffer, setBuffer] = useState<Buffer>(active);
    return (
      <div style={{ width: 700, height: 300, display: 'flex', flexDirection: 'column' }}>
        <EditorSurface
          active={buffer}
          dark={false}
          onSave={save}
          onRetry={vi.fn()}
          onChange={vi.fn()}
          onDismissConflict={(key) => {
            dismiss(key);
            setBuffer({ ...buffer, conflict: undefined });
          }}
          onDiscardConflict={discard}
        />
      </div>
    );
  }
  render(<Fixture />);
  const dialog = page.getByRole('dialog', { name: 'This file changed remotely' });
  await expect.element(dialog.getByText('My unsaved edit', { exact: true })).toBeVisible();
  await dialog.getByRole('button', { name: 'Save my version' }).click();
  expect(save).toHaveBeenCalledExactlyOnceWith('note', true);
  await dialog.getByRole('button', { name: 'Discard my edits' }).click();
  expect(discard).toHaveBeenCalledExactlyOnceWith('note');
  await dialog.getByRole('button', { name: 'Close' }).click();
  await expect.element(dialog).not.toBeInTheDocument();
  expect(dismiss).toHaveBeenCalledExactlyOnceWith('note');
});

function mountFileActions() {
  const context = { kind: 'workspace' as const, id: file.context, server: file.server, path: file.root };
  let buffer = { ...file, text: 'draft', status: 'ready' as const };
  const files = {
    get: vi.fn(() => buffer),
    allTabs: vi.fn(() => [buffer]),
    save: vi.fn(async () => {
      buffer = { ...buffer, original: buffer.text };
    }),
    close: vi.fn(),
    open: vi.fn().mockResolvedValue(undefined),
    move: vi.fn().mockResolvedValue(undefined),
  };
  const refresh = vi.fn();
  const show = vi.fn();
  function Fixture() {
    const dialog = useDialog();
    const actions = useFileActions(context, files, dialog.ask, show, refresh);
    const [error, setError] = useState('');
    function run(action: Promise<unknown>) {
      void action.catch((issue) => setError(issue.message));
    }
    return (
      <>
        <button onClick={() => run(actions.close(file.key))}>Close dirty file</button>
        <button onClick={() => run(actions.create(false, 'docs'))}>Create nested file</button>
        <button onClick={() => run(actions.change(entry('other.md', false), false))}>Rename fixture file</button>
        <button onClick={() => run(actions.change(entry('other.md', false), true))}>Delete fixture file</button>
        <button onClick={() => run(actions.change(entry(file.path, false), true))}>Delete open file</button>
        {error && <p role="alert">{error}</p>}
        {dialog.dialog}
      </>
    );
  }
  render(<Fixture />);
  return { files, refresh, show };
}

it('confirms saving a dirty tab before closing and keeps it open on cancel', async () => {
  const { files, refresh } = mountFileActions();
  const close = page.getByRole('button', { name: 'Close dirty file' });
  const confirmation = page.getByRole('dialog', { name: 'Save changes?' });
  await close.click();
  await confirmation.getByRole('button', { name: 'Cancel' }).click();
  expect(files.close).not.toHaveBeenCalled();
  await close.click();
  await confirmation.getByRole('button', { name: 'Save' }).click();
  await expect.poll(() => files.close.mock.calls.length).toBe(1);
  expect(files.save).toHaveBeenCalledExactlyOnceWith(file.key, false);
  expect(refresh).toHaveBeenCalledOnce();
});

it('validates file creation names and opens a newly created fixture file', async () => {
  const { files, show } = mountFileActions();
  const create = page.getByRole('button', { name: 'Create nested file' });
  const dialog = page.getByRole('dialog', { name: 'New file' });
  await create.click();
  await dialog.getByRole('textbox', { name: 'File name' }).fill('bad/name');
  await dialog.getByRole('button', { name: 'Create' }).click();
  await expect
    .element(page.getByText('Enter a single name without slashes or control characters.', { exact: true }))
    .toBeVisible();
  expect(invoke).not.toHaveBeenCalled();
  await create.click();
  await dialog.getByRole('textbox', { name: 'File name' }).fill('notes.md');
  await dialog.getByRole('button', { name: 'Create' }).click();
  await expect.poll(() => files.open.mock.calls.length).toBe(1);
  expect(invoke).toHaveBeenCalledExactlyOnceWith('file_write', {
    context: file.context,
    path: 'docs/notes.md',
    text: '',
    revision: null,
  });
  expect(show).toHaveBeenCalledOnce();
});

it('renames a fixture file and blocks deletion while that file is open', async () => {
  const { files } = mountFileActions();
  await page.getByRole('button', { name: 'Rename fixture file' }).click();
  const rename = page.getByRole('dialog', { name: 'Rename', exact: true });
  await rename.getByRole('textbox', { name: 'Name' }).fill('new.md');
  await rename.getByRole('button', { name: 'Rename', exact: true }).click();
  expect(files.move).toHaveBeenCalledWith(expect.objectContaining({ id: file.context }), 'other.md', 'new.md');
  await page.getByRole('button', { name: 'Delete open file' }).click();
  await expect
    .element(page.getByText('Close the affected editor tabs before deleting this entry.', { exact: true }))
    .toBeVisible();
  expect(invoke).not.toHaveBeenCalled();
  await page.getByRole('button', { name: 'Delete fixture file' }).click();
  await page.getByRole('dialog', { name: 'Delete other.md?' }).getByRole('button', { name: 'Delete' }).click();
  expect(invoke).toHaveBeenCalledExactlyOnceWith('file_change', {
    context: file.context,
    change: { action: 'remove', path: 'other.md' },
  });
});
