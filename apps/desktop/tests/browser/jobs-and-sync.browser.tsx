import { Tooltip } from 'radix-ui';
import { useState } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import type { Job, JobOutputPage, SessionSyncEntry, SyncedSessionManifest } from '../../src/bridge/types';
import { JobsButton } from '../../src/jobs/JobsButton';
import { SessionSyncSection } from '../../src/settings/SessionSyncSection';
import { useDialog } from '../../src/ui/useDialog';
import { opened, workspace } from './app-fixture';
import { server } from './fixtures';
import { render } from './render';

vi.mock(import('../../src/bridge/client'), async (original) => ({ ...(await original()), call: vi.fn() }));
const invoke = vi.mocked(call);
const running: Job = {
  id: 'active-job',
  process_id: 'fixture-process',
  kind: 'command',
  channel: 'shell',
  thread: null,
  cwd: '/projects/running',
  state: 'running',
  exit_code: null,
  created_at: 1,
  updated_at: 2,
  output_truncated: false,
};
const completed: Job = { ...running, id: 'finished-job', cwd: '/projects/finished', state: 'completed', exit_code: 0 };

beforeEach(() => {
  invoke.mockReset();
});
afterEach(() => vi.useRealTimers());

function JobsFixture() {
  const [selected, setSelected] = useState<string | undefined>(server.name);
  const dialog = useDialog();
  return (
    <Tooltip.Provider>
      <button onClick={() => setSelected(undefined)}>Deselect server</button>
      <JobsButton server={selected} sessions={[]} ask={dialog.ask} openSession={vi.fn()} />
      {dialog.dialog}
    </Tooltip.Provider>
  );
}

it('polls the cached running count, backs off on failures and clears the badge when deselecting the server', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
  invoke
    .mockResolvedValueOnce({ jobs: [running], next_cursor: null })
    .mockRejectedValueOnce(new Error('Temporary list outage'))
    .mockRejectedValueOnce(new Error('Temporary list outage'))
    .mockRejectedValueOnce(new Error('Temporary list outage'))
    .mockRejectedValueOnce(new Error('Temporary list outage'))
    .mockResolvedValueOnce({ jobs: [running, { ...running, id: 'another-job' }], next_cursor: null })
    .mockResolvedValueOnce({ jobs: [running], next_cursor: null });
  render(<JobsFixture />);

  const one = page.getByRole('button', { name: 'Background Jobs, 1 running' });
  await expect.element(one.getByText('1', { exact: true })).toBeVisible();
  expect(invoke).toHaveBeenCalledExactlyOnceWith('jobs_list', {
    server: server.name,
    state: 'running',
    limit: 200,
    cursor: undefined,
    cachedOnly: true,
  });
  await vi.advanceTimersByTimeAsync(10_000);
  const empty = page.getByRole('button', { name: 'Background Jobs', exact: true });
  await expect.element(empty).toBeEnabled();

  for (const [index, delay] of [10_000, 20_000, 30_000, 30_000].entries()) {
    await vi.advanceTimersByTimeAsync(delay - 1);
    expect(invoke).toHaveBeenCalledTimes(index + 2);
    await vi.advanceTimersByTimeAsync(1);
    expect(invoke).toHaveBeenCalledTimes(index + 3);
  }
  const two = page.getByRole('button', { name: 'Background Jobs, 2 running' });
  await expect.element(two.getByText('2', { exact: true })).toBeVisible();
  await vi.advanceTimersByTimeAsync(10_000);
  await expect.element(one).toBeVisible();

  await page.getByRole('button', { name: 'Deselect server' }).click();
  await expect.element(empty).toBeDisabled();
  await vi.advanceTimersByTimeAsync(30_000);
  expect(invoke).toHaveBeenCalledTimes(7);
});

it('filters the drawer, retries live output from the same cursor, and confirms job cancellation', async () => {
  const output: JobOutputPage = {
    job: running,
    chunks: [{ processId: running.process_id, seq: 1, stream: 'stdout', chunk: btoa('Started\n') }],
    next_cursor: 1,
  };
  const readOutput = vi
    .fn()
    .mockResolvedValueOnce(output)
    .mockRejectedValueOnce({ code: 'SSH_DISCONNECTED', message: 'Output temporarily unavailable' })
    .mockResolvedValueOnce({
      ...output,
      chunks: [{ ...output.chunks[0], seq: 2, chunk: btoa('Resumed\n') }],
      next_cursor: 2,
    });
  invoke.mockImplementation(async (command, args) => {
    switch (command) {
      case 'jobs_list':
        return {
          jobs: args && 'state' in args && args.state === 'running' ? [running] : [running, completed],
          next_cursor: null,
        };
      case 'job_output':
        return readOutput(args);
      case 'job_cancel':
        return undefined;
      default:
        throw new Error('Unexpected fixture command: ' + command);
    }
  });
  render(<JobsFixture />);
  await page.getByRole('button', { name: 'Background Jobs, 1 running' }).click();
  const drawer = page.getByRole('dialog', { name: 'Background Jobs' });
  const state = drawer.getByRole('combobox', { name: 'State' });
  const finished = drawer.getByRole('button', { name: /^\/projects\/finished/ });
  await expect.element(state).toHaveValue('all');
  await expect.element(finished).toBeVisible();
  await state.selectOptions('running');
  await expect.element(finished).not.toBeInTheDocument();
  expect(invoke).toHaveBeenCalledWith('jobs_list', { server: server.name, state: 'running' });
  await state.selectOptions('all');
  await expect.element(finished).toBeVisible();

  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
  await drawer.getByRole('button', { name: /^\/projects\/running/ }).click();
  const log = drawer.getByLabelText('Job output');
  await expect.element(log).toHaveTextContent('Started');
  await vi.advanceTimersByTimeAsync(0);
  const alert = drawer.getByRole('alert');
  await expect.element(alert).toHaveTextContent('Output temporarily unavailable');
  await vi.advanceTimersByTimeAsync(1_999);
  expect(readOutput).toHaveBeenCalledTimes(2);
  await vi.advanceTimersByTimeAsync(1);
  await expect.element(alert).not.toBeInTheDocument();
  await expect.element(log).toHaveTextContent('Started Resumed');
  expect(readOutput.mock.calls).toEqual([0, 1, 1].map((after) => [{ server: server.name, id: running.id, after }]));
  vi.useRealTimers();

  await drawer.getByRole('button', { name: 'Cancel', exact: true }).click();
  const confirmation = page.getByRole('dialog', { name: 'Cancel background job?' });
  await confirmation.getByRole('button', { name: 'Keep running' }).click();
  expect(invoke.mock.calls.some(([command]) => command === 'job_cancel')).toBe(false);
  await drawer.getByRole('button', { name: 'Cancel', exact: true }).click();
  await confirmation.getByRole('button', { name: 'Cancel job' }).click();
  expect(invoke).toHaveBeenCalledWith('job_cancel', { server: server.name, id: running.id });
  await expect.element(drawer.getByRole('button', { name: 'Cancellation requested' })).toBeDisabled();
});

it('loads session sync states and refreshes them after pushing and importing', async () => {
  const local = opened.session;
  const manifest: SyncedSessionManifest = {
    session_id: 'remote-session',
    title: 'Remote fixture session',
    cwd: workspace.path,
    created_at: 1,
    updated_at: 2,
    archived: false,
    execution_mode: 'local',
    codex_version: '0.9.0',
    revision: 1,
    rollout_sha256: 'fixture',
    rollout_bytes: 128,
    source_installation: 'remote-fixture',
    synced_at: 3,
  };
  const entries: SessionSyncEntry[] = [
    { session_id: local.id, state: 'local_only', local, manifest: null },
    { session_id: manifest.session_id, state: 'not_imported', local: null, manifest },
  ];
  const pushed = { ...manifest, session_id: local.id, title: local.title };
  const imported = { ...local, id: manifest.session_id, title: manifest.title };
  invoke
    .mockResolvedValueOnce(entries)
    .mockResolvedValueOnce(pushed)
    .mockResolvedValueOnce([{ ...entries[0], state: 'synced', manifest: pushed }, entries[1]])
    .mockResolvedValueOnce(imported)
    .mockResolvedValueOnce([
      { ...entries[0], state: 'synced', manifest: pushed },
      { ...entries[1], state: 'synced', local: imported },
    ]);

  render(<SessionSyncSection server={server.name} />);
  await page.getByText('Session sync', { exact: true }).click();
  await page.getByRole('button', { name: 'Load sessions' }).click();
  await expect.element(page.getByText(local.title)).toBeVisible();
  await expect.element(page.getByText(manifest.title)).toBeVisible();
  await expect.element(page.getByText(/Local changes/)).toBeVisible();
  await expect.element(page.getByText(/Available to import/)).toBeVisible();

  await page.getByRole('button', { name: 'Push local session' }).click();
  await expect.element(page.getByRole('status')).toHaveTextContent('Session pushed.');
  await expect.element(page.getByText(/Local changes/)).not.toBeInTheDocument();

  const importButton = page.getByRole('button', { name: 'Import to this machine' });
  await importButton.click();
  await expect.element(page.getByRole('status')).toHaveTextContent('Session imported on this machine.');
  await expect.element(importButton).not.toBeInTheDocument();
  const args = { server: server.name, operationId: expect.any(String) };
  const list = ['session_sync_list', { ...args, workspace: null }];
  expect(invoke.mock.calls).toEqual([
    list,
    ['session_sync_push', { ...args, sessionId: local.id }],
    list,
    ['session_sync_pull', { ...args, sessionId: manifest.session_id }],
    list,
  ]);
});

it('backs up or confirms replacement for divergent sessions and syncs only safe entries in a batch', async () => {
  const local = opened.session;
  const manifestFor = (sessionId: string, title: string, revision: number): SyncedSessionManifest => ({
    session_id: sessionId,
    title,
    cwd: workspace.path,
    created_at: 1,
    updated_at: 2,
    archived: false,
    execution_mode: 'local',
    codex_version: '0.9.0',
    revision,
    rollout_sha256: `hash-${revision}`,
    rollout_bytes: 128,
    source_installation: 'device-12345678-installation',
    synced_at: 3,
  });
  const backupId = 'backup-diverged';
  const replaceId = 'replace-diverged';
  const skippedId = 'skip-diverged';
  const backupLocal = { ...local, id: backupId, title: 'Backup local session' };
  const replaceLocal = { ...local, id: replaceId, title: 'Replace local session' };
  const skippedLocal = { ...local, id: skippedId, title: 'Skipped conflict session' };
  const localOnly = { ...local, id: 'local-only', title: 'Safe local session' };
  const notImported = manifestFor('remote-new', 'New remote session', 4);
  const remoteNewer = manifestFor('remote-updated', 'Updated remote session', 5);
  const backupManifest = manifestFor(backupId, backupLocal.title, 6);
  const replaceManifest = manifestFor(replaceId, replaceLocal.title, 7);
  const skippedManifest = manifestFor(skippedId, skippedLocal.title, 8);
  let currentEntries: SessionSyncEntry[] = [
    { session_id: localOnly.id, state: 'local_only', local: localOnly, manifest: null },
    { session_id: backupId, state: 'diverged', local: backupLocal, manifest: backupManifest },
    { session_id: replaceId, state: 'diverged', local: replaceLocal, manifest: replaceManifest },
    { session_id: skippedId, state: 'diverged', local: skippedLocal, manifest: skippedManifest },
    { session_id: notImported.session_id, state: 'not_imported', local: null, manifest: notImported },
    { session_id: remoteNewer.session_id, state: 'remote_newer', local, manifest: remoteNewer },
  ];
  invoke.mockImplementation(async (command, args) => {
    if (command === 'session_sync_list') return currentEntries;
    if (command === 'session_sync_push') return notImported;
    if (command === 'session_sync_pull') {
      if (args && 'sessionId' in args) {
        const conflict = 'conflict' in args ? args.conflict : undefined;
        currentEntries = currentEntries.map((entry) =>
          entry.session_id === args.sessionId && conflict !== 'reject' ? { ...entry, state: 'synced' as const } : entry,
        );
      }
      return local;
    }
    throw new Error(`Unexpected sync command: ${command}`);
  });

  render(<SessionSyncSection server={server.name} />);
  await page.getByText('Session sync', { exact: true }).click();
  await page.getByRole('button', { name: 'Load sessions' }).click();
  await expect.element(page.getByText(/Local and remote changes/).first()).toBeVisible();
  await expect.element(page.getByText(/Remote revision 8/)).toBeVisible();
  await expect.element(page.getByText(/synced at/).first()).toBeVisible();
  await expect.element(page.getByText(/source device device-1/).first()).toBeVisible();

  await page.getByRole('button', { name: 'Back up local & import' }).nth(0).click();
  await expect.element(page.getByRole('status')).toHaveTextContent('Session imported on this machine.');
  expect(invoke).toHaveBeenCalledWith(
    'session_sync_pull',
    expect.objectContaining({ sessionId: backupId, conflict: 'keep_local_backup', expectedRevision: 6 }),
  );

  await page.getByRole('button', { name: 'Replace local copy' }).nth(0).click();
  const confirmation = page.getByRole('dialog', { name: 'Replace divergent local session?' });
  await expect.element(confirmation).toBeVisible();
  await expect.element(page.getByText(/revision 7 from device device-1/)).toBeVisible();
  await confirmation.getByRole('button', { name: 'Replace local copy' }).click();
  await expect.element(page.getByRole('status')).toHaveTextContent('Session imported on this machine.');
  expect(invoke).toHaveBeenCalledWith(
    'session_sync_pull',
    expect.objectContaining({ sessionId: replaceId, conflict: 'replace', expectedRevision: 7 }),
  );

  await page.getByRole('button', { name: 'Sync all safe' }).click();
  await expect.element(page.getByRole('status')).toHaveTextContent('Synced 3 sessions; skipped 1 conflicts; failed 0.');
  expect(invoke).toHaveBeenCalledWith('session_sync_push', expect.objectContaining({ sessionId: localOnly.id }));
  expect(invoke).toHaveBeenCalledWith(
    'session_sync_pull',
    expect.objectContaining({ sessionId: notImported.session_id, conflict: 'reject' }),
  );
  expect(invoke).toHaveBeenCalledWith(
    'session_sync_pull',
    expect.objectContaining({ sessionId: remoteNewer.session_id, conflict: 'reject' }),
  );
  expect(
    invoke.mock.calls.some(
      ([command, args]) =>
        command === 'session_sync_pull' && args && 'sessionId' in args && args.sessionId === skippedId,
    ),
  ).toBe(false);
});
