import { beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import type { Catalog } from '../../src/bridge/types';
import { CreateWorkspaceDialog } from '../../src/navigation/CreateWorkspaceDialog';
import { NewWorkspaceFolder } from '../../src/navigation/NewWorkspaceFolder';
import { WorkspaceDialog } from '../../src/navigation/WorkspaceDialog';
import { WorkspacePicker } from '../../src/navigation/WorkspacePicker';
import { entry, server } from './fixtures';
import { render } from './render';

vi.mock(import('../../src/bridge/client'), async (original) => ({ ...(await original()), call: vi.fn() }));
const invoke = vi.mocked(call);
const other = { ...server, id: 'another-server', name: 'another' };
const workspace = { server_id: server.id, server: server.name, path: '/projects/sample', used_at: 1 };
const catalog: Catalog = {
  servers: [server, other],
  workspaces: [workspace, { ...workspace, server_id: other.id, server: other.name, path: '/other' }],
  open_session_ids: [],
  sessions: [],
  live: [],
};

beforeEach(() => {
  invoke.mockReset().mockResolvedValue(undefined);
});

it('limits the workspace picker to the selected server and hands off the chosen workspace', async () => {
  const select = vi.fn().mockResolvedValue(undefined);
  const close = vi.fn();
  render(<WorkspacePicker catalog={catalog} server={server} onSelect={select} onClose={close} onAdd={vi.fn()} />);
  await expect.element(page.getByRole('button', { name: 'another · /other' })).not.toBeInTheDocument();
  await page.getByRole('button', { name: 'fixture · /projects/sample' }).click();
  await expect.poll(() => close.mock.calls.length).toBe(1);
  expect(select).toHaveBeenCalledExactlyOnceWith(workspace);
});

it('lets the user choose a different server when adding a workspace', async () => {
  const add = vi.fn();
  render(<WorkspacePicker catalog={catalog} onSelect={vi.fn()} onClose={vi.fn()} onAdd={add} />);
  await page.getByRole('button', { name: 'Add workspace…' }).click();
  await expect.element(page.getByRole('dialog', { name: 'Choose a server' })).toBeVisible();
  await page.getByRole('button', { name: /^another / }).click();
  expect(add).toHaveBeenCalledExactlyOnceWith(other);
});

it('browses directories, hides files, and opens the selected absolute workspace path', async () => {
  invoke
    .mockResolvedValueOnce('directory-lease')
    .mockResolvedValueOnce({ entries: [entry('sample'), entry('notes.txt', false)], truncated: false })
    .mockResolvedValueOnce({ entries: [], truncated: true });
  const open = vi.fn().mockResolvedValue(undefined);
  const close = vi.fn();
  render(<WorkspaceDialog server={server} onClose={close} onOpen={open} />);
  const path = page.getByPlaceholder('/workspace/project');
  await path.fill('relative');
  await expect.element(page.getByRole('button', { name: 'Browse' })).toBeDisabled();
  await expect.element(page.getByRole('button', { name: 'Open workspace' })).toBeDisabled();
  await path.fill('/projects');
  await page.getByRole('button', { name: 'Browse' }).click();
  await expect.element(page.getByRole('button', { name: 'sample' })).toBeVisible();
  await expect.element(page.getByText('notes.txt')).not.toBeInTheDocument();
  await page.getByRole('button', { name: 'sample' }).click();
  await expect.element(path).toHaveValue('/projects/sample');
  await expect.element(page.getByText('More entries are available. Enter a path directly.')).toBeVisible();
  await page.getByRole('button', { name: 'Open workspace' }).click();
  await expect.poll(() => close.mock.calls.length).toBe(1);
  expect(open).toHaveBeenCalledExactlyOnceWith('fixture', '/projects/sample');
  expect(invoke).toHaveBeenCalledWith('directory_browse', {
    browser: 'directory-lease',
    path: '/projects/sample',
    operationId: expect.any(String),
  });
});

it('rejects a nested folder name and clears validation when the user fixes it', async () => {
  const create = vi.fn().mockResolvedValue(undefined);
  render(<NewWorkspaceFolder parent="/projects" busy={false} onCreate={create} onCancel={vi.fn()} />);
  const name = page.getByRole('textbox', { name: 'Folder name' });
  const submit = page.getByRole('button', { name: 'Create folder' });
  await expect.element(submit).toBeDisabled();
  await name.fill('bad/nested');
  await submit.click();
  await expect
    .element(page.getByRole('alert'))
    .toHaveTextContent('Enter a single folder name without slashes or control characters.');
  expect(create).not.toHaveBeenCalled();
  await name.fill('new-project');
  await expect.element(page.getByRole('alert')).not.toBeInTheDocument();
  await submit.click();
  expect(create).toHaveBeenCalledExactlyOnceWith('new-project');
});

it('retries opening a newly created workspace without creating the folder again', async () => {
  invoke.mockResolvedValueOnce('directory-lease').mockResolvedValueOnce('/projects/new-project');
  const open = vi.fn().mockRejectedValueOnce(new Error('Server busy')).mockResolvedValueOnce(undefined);
  const close = vi.fn();
  render(<CreateWorkspaceDialog parent={{ server: server.name, path: '/projects' }} onOpen={open} onClose={close} />);
  await page.getByRole('textbox', { name: 'Folder name' }).fill('new-project');
  await page.getByRole('button', { name: 'Create folder' }).click();
  await expect
    .element(page.getByRole('alert'))
    .toHaveTextContent('Folder created, but the workspace could not be opened. Server busy');
  await page.getByRole('button', { name: 'Retry opening' }).click();
  await expect.poll(() => close.mock.calls.length).toBe(1);
  expect(open.mock.calls).toEqual([
    ['fixture', '/projects/new-project'],
    ['fixture', '/projects/new-project'],
  ]);
  expect(invoke.mock.calls.filter(([command]) => command === 'directory_create')).toHaveLength(1);
});
