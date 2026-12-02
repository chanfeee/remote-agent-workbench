import { expect, it, vi } from 'vitest';
import { createElement } from 'react';
import { renderToString } from 'react-dom/server';
import { call } from '../bridge/client';
import type { Environment, HistoryPage, SessionOpened, SessionSnapshot } from '../bridge/types';
import { mergeHistory } from './history';
import { permissionLabel } from './permissions';
import { initialChat } from './state';
import { useChats } from './useChats';

vi.mock('../bridge/client', () => ({ call: vi.fn(), failure: (error: unknown) => error, listen: () => () => {} }));
// Exercise the loader's real store and promises without a browser subscription.
vi.mock('react', async (importOriginal) => ({
  ...(await importOriginal<typeof import('react')>()),
  useSyncExternalStore: (_subscribe: unknown, snapshot: () => unknown) => snapshot(),
}));

const session = {
  id: 'thread',
  title: '',
  cwd: '/project',
  created_at: 0,
  updated_at: 0,
  archived: false,
  state: 'idle',
};
const settings = {
  mode: 'agent' as const,
  model: 'fixture',
  effort: null,
  full_access: false,
  approval_policy: 'on-request',
  reviewer: 'user',
};
function snapshot(
  environment: Environment,
  settingsValue: SessionSnapshot['settings'] = { ...settings, model: 'snapshot-model' },
): SessionSnapshot {
  const base = initialChat(session, 'dev', settings, []);
  return {
    status: base.status,
    current_turn: null,
    goal: null,
    plan: null,
    settings: settingsValue,
    environment,
    turn: null,
    pending: [],
    closed: false,
  };
}
const page = (ids: string[], before = false): HistoryPage => ({
  session,
  next_cursor: before ? 'older' : null,
  turns: [
    {
      id: 'turn',
      status: 'completed',
      items_before: before,
      timing: { started_at: 100, completed_at: 200, duration_ms: 100000 },
      items: ids.map((id) => ({ id, kind: 'userMessage', text: id, client_id: null, sent_at: null, phase: null })),
    },
  ],
});
function mountChats() {
  let controller: ReturnType<typeof useChats> | undefined;
  function Harness() {
    controller = useChats(vi.fn(), async () => null);
    return null;
  }
  renderToString(createElement(Harness));
  return controller!;
}

const opened: Extract<SessionOpened, { status: 'open' }> = {
  status: 'open',
  session,
  settings,
  models: [],
  snapshot: snapshot({ status: 'ready' }),
  stream_id: 'reopened',
  epoch: '1',
  checkpoint_seq: '0',
  has_history: true,
};

it('keeps failed history local to its session and discards older requests after a refreshed tail', async () => {
  const chats = mountChats();
  const initial = initialChat(session, 'dev', settings, []);
  initial.historyReady = false;
  initial.draft = 'Unsent draft';
  chats.store.set(session.id, initial);
  vi.mocked(call).mockRejectedValueOnce({ code: 'HISTORY_UNAVAILABLE', message: 'Read failed' });
  await chats.loadHistory(session.id);
  expect(chats.store.get(session.id)).toMatchObject({
    closed: false,
    draft: 'Unsent draft',
    historyReady: false,
    historyLoading: false,
    historyError: { message: 'Read failed', cursor: null },
  });
  chats.update(session.id, (chat) => ({ ...chat, nextCursor: 'older' }));
  let finishOld!: (value: HistoryPage) => void;
  vi.mocked(call).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finishOld = resolve;
      }) as never,
  );
  const old = chats.loadHistory(session.id, 'older');
  expect(chats.loadHistory(session.id, 'older')).toBe(old);
  vi.mocked(call).mockResolvedValueOnce(page(['new'], true) as never);
  await chats.loadHistory(session.id);
  finishOld(page(['stale']));
  await old;
  expect(chats.store.get(session.id)).toMatchObject({
    draft: 'Unsent draft',
    historyReady: true,
    historyLoading: false,
    historyError: null,
    nextCursor: 'older',
  });
  expect(chats.store.get(session.id)?.messages.map((m) => m.id)).toEqual(['new']);
  let active = true;
  vi.mocked(call).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finishOld = resolve;
      }) as never,
  );
  const cancelled = chats.loadHistory(session.id, 'older', () => active);
  const finishInactive = finishOld;
  active = false;
  vi.mocked(call).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finishOld = resolve;
      }) as never,
  );
  const replacement = chats.loadHistory(session.id, 'older');
  finishInactive(page(['hidden']));
  await cancelled;
  expect(chats.store.get(session.id)?.historyLoading).toBe(true);
  const finishBeforeClose = finishOld;
  vi.mocked(call).mockResolvedValueOnce(undefined);
  await chats.close(session.id);
  chats.register(opened, 'dev');
  vi.mocked(call).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finishOld = resolve;
      }) as never,
  );
  const reopened = chats.loadHistory(session.id);
  finishBeforeClose(page(['stale-before-close']));
  await replacement;
  expect(chats.store.get(session.id)?.historyLoading).toBe(true);
  expect(chats.store.get(session.id)?.nextCursor).toBeNull();
  finishOld(page(['reopened']));
  await reopened;
  expect(chats.store.get(session.id)?.messages.map((m) => m.id)).toEqual(['reopened']);
  expect(chats.store.get(session.id)?.historyLoading).toBe(false);
  chats.store.dispose();
});

it('releases a closed chat transcript and reloads history on resume', async () => {
  const chats = mountChats();
  const full = mergeHistory(initialChat(session, 'dev', settings, []), page(['saved'], true));
  chats.store.set(session.id, { ...full, draft: 'Unsent draft' });
  expect(chats.store.get(session.id)?.messages).toHaveLength(1);
  expect(chats.store.get(session.id)?.turns).toHaveProperty('turn');
  vi.mocked(call).mockResolvedValueOnce(undefined);

  await chats.close(session.id);
  expect(chats.store.get(session.id)).toMatchObject({
    closed: true,
    messages: [],
    draft: 'Unsent draft',
    nextCursor: null,
  });
  expect(Object.keys(chats.store.get(session.id)!.turns)).toEqual([]);
  expect(chats.store.getSummaries()[session.id]?.closed).toBe(true);
  chats.register(opened, 'dev');
  vi.mocked(call).mockResolvedValueOnce(page(['saved']) as never);
  await chats.loadHistory(session.id);
  expect(chats.store.get(session.id)).toMatchObject({
    closed: false,
    draft: 'Unsent draft',
    messages: [{ id: 'saved' }],
  });
  chats.store.dispose();
});

it('merges older fragments and refreshed tails in native order without duplicates or invented timestamps', () => {
  let chat = initialChat(session, 'dev', settings, []);
  chat = mergeHistory(chat, page(['b', 'c'], true));
  expect(chat.messages[0].sentAt).toBeUndefined();
  expect(chat.messages[0].canEdit).toBe(false);
  chat = mergeHistory(chat, page(['a', 'b']), true);
  expect(chat.messages.map((m) => m.id)).toEqual(['a', 'b', 'c']);
  expect(chat.messages[0].sentAt).toBe(100);
  expect(chat.messages[0].canEdit).toBe(true);
  chat.messages.push({ id: 'live', turn: 'turn', role: 'assistant', text: 'stream' });
  chat = mergeHistory(chat, page(['c', 'd'], true));
  expect(chat.messages.map((m) => m.id)).toEqual(['a', 'b', 'c', 'd', 'live']);
  chat = mergeHistory(chat, page(['a', 'b']), true);
  expect(chat.messages.map((m) => m.id)).toEqual(['a', 'b', 'c', 'd', 'live']);
});

it('retains live title, turn status and completed text when an older page is stale', () => {
  const tail = page(['answer'], true);
  const item = { ...tail.turns[0].items[0], kind: 'agentMessage', text: 'complete' };
  let chat = mergeHistory(initialChat(session, 'dev', settings, []), {
    ...tail,
    turns: [{ ...tail.turns[0], items: [item] }],
  });
  chat = { ...chat, session: { ...session, title: 'Live title' } };
  const older = {
    ...tail,
    turns: [{ ...tail.turns[0], status: 'inProgress', items: [{ ...item, text: 'longer stale fragment' }] }],
  };
  const merged = mergeHistory(chat, older, true);
  expect(merged.session.title).toBe('Live title');
  expect(merged.turns.turn.status).toBe('completed');
  expect(merged.messages[0]).toMatchObject({ text: 'complete', complete: true });
});

const ready: Environment = { status: 'ready' };
const reconnecting: Environment = { status: 'reconnecting', attempt: 1, max_attempts: 10, retry_in_ms: 0 };

it.each([
  { stale: reconnecting, live: ready },
  { stale: ready, live: reconnecting },
])('keeps live $live.status when a delayed snapshot reports $stale.status', async ({ stale, live }) => {
  const chats = mountChats();
  chats.store.set(session.id, initialChat(session, 'dev', settings, []));

  let resolveSnapshot!: (value: SessionSnapshot) => void;
  vi.mocked(call).mockReset();
  vi.mocked(call).mockResolvedValueOnce(undefined as never);
  vi.mocked(call).mockImplementationOnce(() => new Promise((resolve) => (resolveSnapshot = resolve)) as never);
  const action = chats.action(session.id, { action: 'settings', settings: { model: 'requested-model' } });
  await Promise.resolve();
  expect(resolveSnapshot).toBeTypeOf('function');

  chats.store.receive(session.id, { type: 'environment_changed', state: stale });
  chats.store.receive(session.id, { type: 'environment_changed', state: live });
  resolveSnapshot(snapshot(stale));
  await action;

  expect(chats.store.get(session.id)?.environment).toBe(live);
  expect(chats.store.get(session.id)?.settings.model).toBe('snapshot-model');
  chats.store.dispose();
});

it('keeps newer live permissions when an earlier snapshot would show Custom permissions', async () => {
  const chats = mountChats();
  chats.store.set(session.id, initialChat(session, 'dev', settings, []));

  let resolveSnapshot!: (value: SessionSnapshot) => void;
  vi.mocked(call).mockReset();
  vi.mocked(call).mockResolvedValueOnce(undefined as never);
  vi.mocked(call).mockImplementationOnce(() => new Promise((resolve) => (resolveSnapshot = resolve)) as never);
  const action = chats.action(session.id, { action: 'settings', settings: { model: 'requested-model' } });
  await Promise.resolve();
  expect(resolveSnapshot).toBeTypeOf('function');

  const updated = {
    ...settings,
    mode: 'plan' as const,
    model: 'live-model',
    reviewer: 'auto_review',
  };
  chats.store.receive(session.id, { type: 'settings_changed', settings: updated });
  const stale = { ...settings, model: 'stale-model', full_access: false, approval_policy: 'never' };
  expect(permissionLabel(stale)).toBe('Custom permissions');
  resolveSnapshot(snapshot(ready, stale));
  await action;

  expect(chats.store.get(session.id)?.settings).toEqual(updated);
  expect(permissionLabel(chats.store.get(session.id)!.settings)).toBe('Auto-review');
  expect(chats.store.get(session.id)?.composerMode).toBe('plan');
  chats.store.dispose();
});

it('accepts snapshot permissions and synchronizes composer mode when no live update arrived', async () => {
  const chats = mountChats();
  chats.store.set(session.id, initialChat(session, 'dev', settings, []));

  vi.mocked(call).mockReset();
  vi.mocked(call).mockResolvedValueOnce(undefined as never);
  vi.mocked(call).mockResolvedValueOnce(
    snapshot(ready, {
      ...settings,
      mode: 'plan',
      model: 'confirmed-model',
      full_access: true,
      approval_policy: 'never',
    }) as never,
  );
  await chats.action(session.id, { action: 'settings', settings: { model: 'requested-model' } });

  expect(chats.store.get(session.id)?.settings).toMatchObject({
    model: 'confirmed-model',
    mode: 'plan',
    full_access: true,
    approval_policy: 'never',
  });
  expect(permissionLabel(chats.store.get(session.id)!.settings)).toBe('Full Access');
  expect(chats.store.get(session.id)?.composerMode).toBe('plan');
  chats.store.dispose();
});

it.each(['revert', 'reloadEdit'] as const)('keeps live permissions over a stale %s snapshot', async (operation) => {
  const chats = mountChats();
  chats.store.set(session.id, initialChat(session, 'dev', settings, []));
  vi.mocked(call).mockReset();

  const updated = { ...settings, mode: 'plan' as const, model: 'live-model', reviewer: 'auto_review' };
  const stale = { ...settings, model: 'stale-model', full_access: true };
  let pending: Promise<void>;
  if (operation === 'revert') {
    let finishRevert!: (value: { history: HistoryPage; snapshot: SessionSnapshot }) => void;
    vi.mocked(call).mockImplementationOnce(() => new Promise((resolve) => (finishRevert = resolve)) as never);
    pending = chats.revert(session.id, 'turn');
    await Promise.resolve();
    chats.store.receive(session.id, { type: 'settings_changed', settings: updated });
    finishRevert({ history: page(['reverted']), snapshot: snapshot(ready, stale) });
  } else {
    let finishSnapshot!: (value: SessionSnapshot) => void;
    vi.mocked(call).mockResolvedValueOnce(page(['reloaded']) as never);
    vi.mocked(call).mockImplementationOnce(() => new Promise((resolve) => (finishSnapshot = resolve)) as never);
    pending = chats.reloadEdit(session.id);
    await Promise.resolve();
    await Promise.resolve();
    expect(finishSnapshot).toBeTypeOf('function');
    chats.store.receive(session.id, { type: 'settings_changed', settings: updated });
    finishSnapshot(snapshot(ready, stale));
  }

  await pending;
  expect(chats.store.get(session.id)?.settings).toEqual(updated);
  expect(permissionLabel(chats.store.get(session.id)!.settings)).toBe('Auto-review');
  expect(chats.store.get(session.id)?.composerMode).toBe('plan');
  chats.store.dispose();
});

it.each(['revert', 'reloadEdit'] as const)(
  'does not reopen a closed session after delayed %s results',
  async (operation) => {
    const chats = mountChats();
    const initial = initialChat(session, 'dev', settings, []);
    initial.edit = { id: 'edit', clientId: 'edit-client', turn: 'turn', text: 'message', removedTurns: [] };
    chats.store.set(session.id, initial);
    vi.mocked(call).mockReset();

    let finishSnapshot!: (value: SessionSnapshot) => void;
    let pending: Promise<void>;
    if (operation === 'revert') {
      let finishRevert!: (value: { history: HistoryPage; snapshot: SessionSnapshot }) => void;
      vi.mocked(call).mockImplementationOnce(() => new Promise((resolve) => (finishRevert = resolve)) as never);
      pending = chats.revert(session.id, 'turn');
      await Promise.resolve();
      vi.mocked(call).mockResolvedValueOnce(undefined as never);
      await chats.close(session.id);
      finishRevert({ history: page(['history']), snapshot: snapshot({ status: 'ready' }) });
    } else {
      vi.mocked(call).mockResolvedValueOnce(page(['history']) as never);
      vi.mocked(call).mockImplementationOnce(() => new Promise((resolve) => (finishSnapshot = resolve)) as never);
      pending = chats.reloadEdit(session.id);
      await Promise.resolve();
      await Promise.resolve();
      expect(finishSnapshot).toBeTypeOf('function');
      vi.mocked(call).mockResolvedValueOnce(undefined as never);
      await chats.close(session.id);
      finishSnapshot(snapshot({ status: 'ready' }));
    }

    await pending;
    expect(chats.store.get(session.id)).toMatchObject({ closed: true, environment: { status: 'closed' } });
    chats.store.dispose();
  },
);
