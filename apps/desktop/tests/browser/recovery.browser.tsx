import { Tooltip } from 'radix-ui';
import { useSyncExternalStore } from 'react';
import { beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import type { CachedSession, Catalog, Goal } from '../../src/bridge/types';
import { GoalProgress } from '../../src/chat/composer/GoalProgress';
import { PendingMessage } from '../../src/chat/drafts/PendingMessage';
import { DraftStore } from '../../src/chat/drafts/store';
import { ArchivedSessions } from '../../src/settings/ArchivedSessions';
import { render } from './render';

vi.mock(import('../../src/bridge/client'), async (original) => ({ ...(await original()), call: vi.fn() }));
const invoke = vi.mocked(call);
beforeEach(() => {
  invoke.mockReset();
});

const archived = (id: string, title: string, cwd: string): CachedSession => ({
  server_id: 'archive-fixture',
  server: 'fixture',
  session: { id, title, cwd, state: 'idle', archived: true, created_at: 1, updated_at: 2 },
});

function mountArchived() {
  render(
    <Tooltip.Provider>
      <ArchivedSessions />
    </Tooltip.Provider>,
  );
  return page.getByRole('textbox', { name: 'Search archived sessions' });
}

const archiveCatalog = (...sessions: CachedSession[]): Catalog => ({
  sessions,
  open_session_ids: [],
  servers: [],
  workspaces: [],
  live: [],
});

it('searches archived sessions by workspace and clears the no-results state', async () => {
  invoke.mockResolvedValue(
    archiveCatalog(archived('one', 'First session', '/logs'), archived('two', 'Second session', '/samples')),
  );
  const search = mountArchived();
  await expect.element(page.getByText('First session', { exact: true })).toBeVisible();
  await search.fill('/SAMPLES');
  await expect.element(page.getByText('Second session', { exact: true })).toBeVisible();
  await expect.element(page.getByText('First session', { exact: true })).not.toBeInTheDocument();
  await search.fill('unmatched-query');
  await expect.element(page.getByText('No matching sessions', { exact: true })).toBeVisible();
  await search.fill('');
  await expect.element(page.getByText('First session', { exact: true })).toBeVisible();
});

it('retries loading archives and restores a session without opening it', async () => {
  invoke
    .mockRejectedValueOnce(new Error('Archive temporarily unavailable'))
    .mockResolvedValueOnce(archiveCatalog(archived('one', 'First session', '/logs')))
    .mockResolvedValueOnce(undefined)
    .mockResolvedValueOnce(archiveCatalog());
  mountArchived();
  await expect.element(page.getByRole('alert')).toHaveTextContent('Archive temporarily unavailable');
  await page.getByRole('button', { name: 'Refresh archived sessions' }).click();
  await page.getByRole('button', { name: 'Restore', exact: true }).click();
  await expect.element(page.getByText('No archived sessions', { exact: true })).toBeVisible();
  expect(invoke.mock.calls).toEqual([
    ['catalog', { archived: true }],
    ['catalog', { archived: true }],
    ['session_metadata', { id: 'one', name: null, archived: false }],
    ['catalog', { archived: true }],
  ]);
});

function mountPending() {
  const store = new DraftStore();
  const key = store.ensure({ server: 'fixture', path: '/project' });
  store.update(key, (draft) => ({
    ...draft,
    text: 'Separate composer draft',
    error: 'Session is offline',
    pending: {
      action: { action: 'submit', text: 'Old message' },
      text: 'Old message',
      mode: 'code',
      settings: {},
      sentAt: 1,
    },
  }));
  const submit = vi.fn().mockResolvedValue(undefined);
  function Fixture() {
    const draft = useSyncExternalStore(
      (change) => store.subscribe(key, change),
      () => store.get(key)!,
    );
    return <PendingMessage draft={draft} store={store} draftKey={key} submit={submit} />;
  }
  render(<Fixture />);
  return { submit, store, key };
}

it('edits an unsent message, validates it, and retries with the revised text', async () => {
  const { submit, store, key } = mountPending();
  await page.getByRole('button', { name: 'Edit', exact: true }).click();
  const edit = page.getByRole('textbox', { name: 'Unsent message' });
  const save = page.getByRole('button', { name: 'Save message' });
  await edit.fill('   ');
  await expect.element(save).toBeDisabled();
  await edit.fill('  Revised pending message  ');
  await save.click();
  await expect.element(page.getByText('Revised pending message', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Retry' }).click();
  expect(submit).toHaveBeenCalledExactlyOnceWith(key, { action: 'submit', text: 'Revised pending message' });
  expect(store.get(key)?.text).toBe('Separate composer draft');
});

it('discards a failed submission while preserving a separate composer draft', async () => {
  const { submit, store, key } = mountPending();
  await page.getByRole('button', { name: 'Discard' }).click();
  await expect.element(page.getByRole('alert')).not.toBeInTheDocument();
  await expect.element(page.getByText('Old message', { exact: true })).not.toBeInTheDocument();
  expect(store.get(key)).toMatchObject({ text: 'Separate composer draft', pending: null, error: null });
  expect(submit).not.toHaveBeenCalled();
});

const goal: Goal = {
  thread_id: 'fixture',
  objective: 'Finish the fixture',
  status: 'paused',
  token_budget: 100,
  tokens_used: 10,
  time_used_seconds: 1,
};

function mountGoal(value: Goal, running = false, planning = false) {
  const action = vi.fn().mockResolvedValue(undefined);
  render(
    <Tooltip.Provider>
      <GoalProgress
        goal={value}
        running={running}
        planning={planning}
        busy={false}
        ready
        perform={action}
        onNewGoal={vi.fn().mockResolvedValue(undefined)}
      />
    </Tooltip.Provider>,
  );
  return action;
}

it('pauses an active goal after the current turn', async () => {
  const action = mountGoal({ ...goal, status: 'active' }, true);
  await page.getByRole('button', { name: 'Pause after this turn' }).click();
  expect(action).toHaveBeenCalledExactlyOnceWith({ action: 'goal', goal: { action: 'pause' } });
});

it('disables goal resumption while a planning turn is running', async () => {
  const action = mountGoal(goal, true, true);
  await expect.element(page.getByRole('button', { name: 'Resume goal' })).toBeDisabled();
  expect(action).not.toHaveBeenCalled();
});

it('updates the token budget without replacing the existing goal objective', async () => {
  const action = mountGoal(goal);
  await page.getByRole('button', { name: 'Goal options' }).click();
  await page.getByRole('button', { name: 'Edit goal and budget…' }).click();
  await page.getByRole('spinbutton', { name: /^Token budget/ }).fill('200');
  await page.getByRole('button', { name: 'Save changes' }).click();
  await expect.element(page.getByRole('button', { name: 'Save changes' })).not.toBeInTheDocument();
  expect(action).toHaveBeenCalledExactlyOnceWith({ action: 'goal', goal: { action: 'budget', token_budget: 200 } });
});
