import { Tooltip } from 'radix-ui';
import { beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import type { Transfer } from '../../src/bridge/files';
import { accept, transferStore } from '../../src/transfers/store';
import { TransferButton } from '../../src/transfers/TransferButton';
import { render } from './render';

vi.mock(import('../../src/bridge/client'), async (original) => ({ ...(await original()), call: vi.fn() }));
const invoke = vi.mocked(call);

const upload: Transfer = {
  id: 'upload',
  name: 'fixture data',
  server: 'fixture',
  workspace: '/project',
  destination: 'data',
  direction: 'upload',
  status: 'running',
  active: true,
  owned: true,
  bytes: 25,
  total: 100,
  files: 2,
  completed: 0,
  skipped: 0,
  message: null,
  error_code: null,
  conflict: null,
};

beforeEach(async () => {
  invoke.mockReset().mockResolvedValue([]);
  await transferStore.refresh();
  invoke.mockClear();
});

function mountTransfers(...tasks: Transfer[]) {
  tasks.forEach(accept);
  const done = async () => {};
  const actions = {
    pick: done,
    upload: done,
    download: done,
    pause: vi.fn(done),
    resume: vi.fn(done),
    cancel: vi.fn(done),
    remove: vi.fn(done),
  };
  const report = vi.fn();
  render(
    <Tooltip.Provider>
      <TransferButton actions={actions} report={report} />
    </Tooltip.Provider>,
  );
  return { ...actions, report, button: page.getByRole('button', { name: 'File transfers' }) };
}

it('updates transfer progress from new events while the drawer stays closed', async () => {
  const { button } = mountTransfers(upload);
  await expect.element(button).toHaveAttribute('aria-description', expect.stringContaining('25%'));
  accept({ ...upload, bytes: 60 });
  await expect.element(button).toHaveAttribute('aria-description', expect.stringContaining('60%'));
  await expect.element(page.getByRole('dialog', { name: 'File transfers' })).not.toBeInTheDocument();
});

it('pauses an active transfer and resumes or cancels the paused transfer', async () => {
  const { button, pause, resume, cancel } = mountTransfers(upload);
  await button.click();
  await page.getByRole('button', { name: 'Pause transfer' }).click();
  expect(pause).toHaveBeenCalledExactlyOnceWith(upload);
  const paused = { ...upload, status: 'paused', active: false } as const;
  accept(paused);
  await page.getByRole('button', { name: 'Resume transfer' }).click();
  await page.getByRole('button', { name: 'Cancel transfer' }).click();
  expect(resume).toHaveBeenCalledExactlyOnceWith(paused);
  expect(cancel).toHaveBeenCalledExactlyOnceWith(paused);
});

it('applies a conflict choice to matching files only after the user checks the option', async () => {
  const conflict = {
    ...upload,
    status: 'conflict',
    active: false,
    conflict: { path: 'data/fixture.txt', source: 'file', destination: 'file' },
  } as const;
  const { button, resume } = mountTransfers(conflict);
  await button.click();
  await expect.element(page.getByRole('button', { name: 'Merge' })).not.toBeInTheDocument();
  await page.getByRole('checkbox', { name: 'Apply to matching conflicts in this transfer' }).click();
  await page.getByRole('button', { name: 'Keep both' }).click();
  expect(resume).toHaveBeenCalledExactlyOnceWith(conflict, 'keep_both', true);
});

it('clears finished transfers while keeping active entries out of the remove request', async () => {
  const finished = { ...upload, id: 'finished', status: 'completed', active: false } as const;
  const { button, remove } = mountTransfers(upload, finished);
  await button.click();
  await page.getByRole('button', { name: 'Clear finished' }).click();
  expect(remove).toHaveBeenCalledExactlyOnceWith(['finished']);
  await page.getByRole('button', { name: 'Close transfers' }).click();
  await expect.element(page.getByRole('dialog', { name: 'File transfers' })).not.toBeInTheDocument();
});

it('paginates skipped entries and resets the cursor when returning to the first page', async () => {
  const { button } = mountTransfers({ ...upload, skipped: 2 });
  invoke
    .mockResolvedValueOnce({ paths: ['first.txt'], next: 1 })
    .mockResolvedValueOnce({ paths: ['second.txt'], next: null })
    .mockResolvedValueOnce({ paths: ['first.txt'], next: 1 });
  await button.click();
  await page.getByRole('button', { name: '2 skipped' }).click();
  await expect.element(page.getByText('first.txt', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Next entries' }).click();
  await expect.element(page.getByText('second.txt', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Back to first entries' }).click();
  await expect.element(page.getByText('first.txt', { exact: true })).toBeVisible();
  expect(invoke.mock.calls).toEqual([
    ['transfer_skipped', { id: 'upload', after: null }],
    ['transfer_skipped', { id: 'upload', after: 1 }],
    ['transfer_skipped', { id: 'upload', after: null }],
  ]);
});

it('offers restart for an invalid checkpoint and passes the restart flag', async () => {
  const paused: Transfer = { ...upload, status: 'paused', active: false, error_code: 'TRANSFER_CHECKPOINT' };
  const { button, resume } = mountTransfers(paused);
  await button.click();
  await page.getByRole('button', { name: 'Restart file' }).click();
  expect(resume).toHaveBeenCalledExactlyOnceWith(paused, undefined, false, true);
});

it('shows ownership of another window and leaves its transfer controls unavailable', async () => {
  const { button } = mountTransfers({ ...upload, owned: false });
  await button.click();
  await expect.element(page.getByText(/Another window/)).toBeVisible();
  await expect.element(page.getByRole('button', { name: 'Pause transfer' })).not.toBeInTheDocument();
  await expect.element(page.getByRole('button', { name: 'Cancel transfer' })).not.toBeInTheDocument();
});

it('routes reveal and history removal for a completed download through the mocked bridge', async () => {
  const download: Transfer = { ...upload, direction: 'download', active: false, status: 'completed' };
  const { button, remove } = mountTransfers(download);
  await button.click();
  await page.getByRole('button', { name: 'Show in Finder' }).click();
  expect(invoke).toHaveBeenCalledExactlyOnceWith('transfer_reveal', { id: download.id });
  await page.getByRole('button', { name: 'Remove from history' }).click();
  expect(remove).toHaveBeenCalledExactlyOnceWith([download.id]);
});
