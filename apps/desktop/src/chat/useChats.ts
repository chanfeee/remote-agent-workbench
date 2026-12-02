import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { call, failure, listen } from '../bridge/client';
import type { SessionAction } from '../bridge/session';
import { SessionStreams } from '../bridge/sessionStream';
import type { SessionOpened } from '../bridge/types';
import type { Ask } from '../ui/useDialog';
import { mergeHistory, replaceHistory } from './history';
import { applySnapshot, initialChat, reduceBatch } from './state';
import { ChatStore } from './store';
import { markTtft, startTtft, type TtftTrace } from './ttft';

interface HistoryChain {
  epoch: number;
  mutating?: boolean;
  request?: { id: number; cursor: string | null; task: Promise<void>; active: () => boolean };
}

export function useChats(report: (error: unknown) => void, ask: Ask) {
  const [store] = useState(() => new ChatStore());
  const chats = useSyncExternalStore(store.subscribeSummaries, store.getSummaries);
  const [streams] = useState(() => new SessionStreams());
  const traces = useRef(new Map<string, TtftTrace>());
  const update = store.update;
  const history = useRef(new Map<string, HistoryChain>());
  const requestId = useRef(0);
  const newThreads = useRef(new Set<string>());
  const invalidateHistory = useCallback(
    (id: string, mutating = false) => {
      const epoch = ++requestId.current;
      history.current.set(id, { epoch, mutating });
      update(id, (chat) => (chat.historyLoading ? { ...chat, historyLoading: false } : chat));
      return epoch;
    },
    [update],
  );
  const releaseClosed = useCallback(
    (id: string) => {
      history.current.delete(id);
      traces.current.delete(id);
      newThreads.current.delete(id);
      // Keep the resume UI and unsent work while releasing the transcript and tool output.
      update(id, (chat) => ({
        ...initialChat(chat.session, chat.server, chat.settings, []),
        closed: true,
        environment: { status: 'closed' },
        status: chat.status,
        warning: chat.warning,
        draft: chat.draft,
        draftReferences: chat.draftReferences,
        edit: chat.edit,
      }));
    },
    [update],
  );
  const loadHistory = useCallback(
    (id: string, cursor: string | null = null, active: () => boolean = () => true, refresh = false) => {
      const chat = store.get(id);
      if (!chat || chat.closed || !active()) return Promise.resolve();
      let chain = history.current.get(id);
      if (chain?.mutating || (cursor !== null && cursor !== chat.nextCursor)) return Promise.resolve();
      const running = chain?.request;
      if (!refresh && running?.active() && (cursor !== null || cursor === running.cursor)) return running.task;
      if (cursor === null || !chain) {
        chain = { epoch: ++requestId.current };
        history.current.set(id, chain);
      }
      const epoch = chain.epoch;
      const request = ++requestId.current;
      const current = () => {
        const latest = history.current.get(id);
        return latest?.epoch === epoch && latest.request?.id === request;
      };
      update(id, (chat) => ({ ...chat, historyLoading: true, historyError: null }));
      const sessionAtRequest = chat.session;
      // The open response establishes an empty first tail for a thread with no persisted binding.
      const tail =
        cursor === null && newThreads.current.delete(id)
          ? Promise.resolve({ session: sessionAtRequest, turns: [], next_cursor: null })
          : call('session_history', { id, cursor });
      const task = tail
        .then((page) => {
          if (current() && active())
            update(id, (latest) => ({
              ...mergeHistory(latest, page, cursor !== null, sessionAtRequest),
              historyReady: cursor === null || latest.historyReady,
            }));
        })
        .catch((error) => {
          if (!current() || !active()) return;
          update(id, (chat) => ({ ...chat, historyError: { message: failure(error).message, cursor } }));
        })
        .finally(() => {
          if (!current()) return;
          delete chain.request;
          update(id, (chat) => ({ ...chat, historyLoading: false }));
        });
      chain.request = { id: request, cursor, task, active };
      return task;
    },
    [store, update],
  );
  useEffect(
    () =>
      listen((event) => {
        if (event.kind !== 'session_batch' && event.kind !== 'session_checkpoint') return;
        return streams.receive(
          event,
          (delivery) => {
            const id = delivery.session_id;
            if (store.get(id)?.closed) return;
            if (delivery.kind === 'session_batch') {
              store.receiveBatch(id, delivery.entries);
              const trace = traces.current.get(id);
              if (
                trace &&
                delivery.entries.some(
                  (entry) =>
                    (entry.type === 'message' || entry.type === 'plan_message') &&
                    entry.text &&
                    (!trace.turn || trace.turn === entry.turn_id) &&
                    !store.get(id)?.discardedTurns.includes(entry.turn_id),
                )
              ) {
                markTtft(trace, 'first_assistant_batch');
                traces.current.delete(id);
              }
            } else {
              // Snapshot pending requests are authoritative. Journaled terminals and
              // metadata still carry information that an active-turn snapshot omits.
              const controls = delivery.pending_controls.filter(
                (entry) =>
                  entry.type === 'turn_completed' ||
                  entry.type === 'closed' ||
                  entry.type === 'session_updated' ||
                  entry.type === 'interaction_required',
              );
              update(id, (chat) =>
                reduceBatch(applySnapshot({ ...chat, mcpProgress: new Map() }, delivery.snapshot), controls),
              );
            }
            if (store.get(id)?.closed) releaseClosed(id);
            else if (delivery.kind === 'session_checkpoint') void loadHistory(id, null, undefined, true).catch(report);
          },
          (position) => call('session_ack', position),
          (position) => call('session_stream_resync', position),
          report,
        );
      }),
    [loadHistory, releaseClosed, report, update, store, streams],
  );
  const register = useCallback(
    (opened: Extract<SessionOpened, { status: 'open' }>, server: string) => {
      const id = opened.session.id;
      const previous = store.get(id);
      const stream = streams.current(id);
      if (previous && stream?.id === opened.stream_id && stream.epoch === opened.epoch)
        return store.set(id, { ...previous, models: opened.models });
      invalidateHistory(id);
      if (opened.has_history) newThreads.current.delete(id);
      else newThreads.current.add(id);
      let chat = applySnapshot(initialChat(opened.session, server, opened.settings, opened.models), opened.snapshot);
      chat.historyReady = false;
      if (previous)
        chat = {
          ...chat,
          status: { ...chat.status, usage: chat.status.usage ?? previous.status.usage },
          messages: previous.messages,
          turns: { ...previous.turns, ...chat.turns },
          draft: previous.draft,
          draftReferences: previous.draftReferences,
          edit: previous.edit && {
            ...previous.edit,
            busy: false,
            uncertain: previous.edit.uncertain || previous.edit.busy,
          },
          discardedTurns: previous.discardedTurns,
          scroll: previous.scroll,
        };
      store.set(id, chat);
      streams.register(id, opened);
      if (chat.closed) releaseClosed(id);
    },
    [invalidateHistory, releaseClosed, store, streams],
  );
  const action = useCallback(
    async (id: string, action: SessionAction, sendTrace?: TtftTrace) => {
      const stream = streams.current(id);
      const current = () => streams.current(id) === stream;
      const trace = action.action === 'submit' ? (sendTrace ?? startTtft()) : undefined;
      const message = action.action === 'submit' || action.action === 'steer' ? action : null;
      const clientId = message ? (message.client_id ?? crypto.randomUUID()) : null;
      if (message && clientId) {
        update(id, (chat) =>
          chat.messages.some((item) => item.clientId === clientId)
            ? chat
            : {
                ...chat,
                messages: [
                  ...chat.messages,
                  {
                    id: clientId,
                    clientId,
                    role: 'user',
                    text: message.text,
                    sentAt: Math.floor(Date.now() / 1000),
                    turn: message.action === 'steer' ? message.turn : undefined,
                  },
                ],
              },
        );
      }
      try {
        const wireAction =
          action.action === 'submit' || action.action === 'steer' ? { ...action, client_id: clientId! } : action;
        if (trace) traces.current.set(id, trace);
        const receipt = await call('session_action', { id, action: wireAction });
        if (trace) {
          trace.turn = receipt?.turn_id;
          markTtft(trace, 'invoke_receipt');
        }
        if (!current()) return;
        if (action.action === 'goal' && action.goal.action === 'set')
          update(id, (chat) => ({
            ...chat,
            composerMode: chat.composerMode === 'goal' ? 'code' : chat.composerMode,
          }));
        if (message && clientId)
          update(id, (chat) => ({
            ...chat,
            draftReferences:
              chat.edit?.clientId !== clientId && chat.draft.trim() === message.text ? undefined : chat.draftReferences,
            draft: chat.edit?.clientId !== clientId && chat.draft.trim() === message.text ? '' : chat.draft,
            messages: chat.messages.map((item) =>
              item.clientId === clientId
                ? { ...item, turn: receipt?.turn_id ?? item.turn, sentAt: receipt?.sent_at ?? item.sentAt }
                : item,
            ),
          }));
      } catch (error) {
        if (trace && traces.current.get(id) === trace) traces.current.delete(id);
        if (clientId && current())
          update(id, (chat) => ({ ...chat, messages: chat.messages.filter((item) => item.id !== clientId) }));
        throw error;
      }
      if (action.action === 'settings' || action.action === 'goal') {
        try {
          const chat = store.get(id);
          const atRequest = {
            usage: chat?.status.usage,
            environment: chat?.environment,
            settings: chat?.settings,
          };
          const snapshot = await call('session_snapshot', { id });
          if (current()) update(id, (chat) => (chat.closed ? chat : applySnapshot(chat, snapshot, atRequest)));
        } catch (error) {
          if (action.action === 'goal' && action.goal.action === 'set')
            throw {
              ...failure(error),
              outcome_unknown: true,
              message:
                'The goal was submitted, but its state could not be read. Inspect this session before trying again.',
            };
          throw error;
        }
      }
      if (action.action === 'approve' || action.action === 'interact')
        update(id, (chat) => ({ ...chat, questions: chat.questions.filter((q) => q.id !== action.request) }));
    },
    [store, streams, update],
  );
  const revert = useCallback(
    async (id: string, turn: string) => {
      const epoch = invalidateHistory(id, true);
      const chat = store.get(id);
      const atRequest = {
        environment: chat?.environment,
        settings: chat?.settings,
      };
      try {
        const result = await call('session_revert', { id, beforeTurnId: turn });
        if (history.current.get(id)?.epoch === epoch)
          update(id, (chat) => ({
            ...applySnapshot(replaceHistory(chat, result.history, chat.edit?.removedTurns), result.snapshot, atRequest),
            edit: chat.edit && { ...chat.edit, reverted: true, uncertain: false },
          }));
      } finally {
        const chain = history.current.get(id);
        if (chain?.epoch === epoch) chain.mutating = false;
      }
    },
    [invalidateHistory, store, update],
  );
  const reloadEdit = useCallback(
    async (id: string) => {
      const epoch = invalidateHistory(id, true);
      try {
        const page = await call('session_history', { id, cursor: null });
        const chat = store.get(id);
        const atRequest = {
          environment: chat?.environment,
          settings: chat?.settings,
        };
        const snapshot = await call('session_snapshot', { id });
        if (history.current.get(id)?.epoch === epoch)
          update(id, (chat) => {
            const submitted = page.turns.some((t) => t.items.some((i) => i.client_id === chat.edit?.clientId));
            const reverted = !page.turns.some((t) => chat.edit?.removedTurns.includes(t.id));
            return {
              ...applySnapshot(
                replaceHistory(chat, page, reverted ? chat.edit?.removedTurns : []),
                snapshot,
                atRequest,
              ),
              edit: !submitted && chat.edit ? { ...chat.edit, reverted, uncertain: false } : undefined,
            };
          });
      } finally {
        const chain = history.current.get(id);
        if (chain?.epoch === epoch) chain.mutating = false;
      }
    },
    [invalidateHistory, store, update],
  );
  const close = useCallback(
    async (id: string) => {
      const stream = streams.current(id);
      const epoch = invalidateHistory(id, true);
      try {
        await call('session_close', { id });
        if (streams.current(id) !== stream) return;
        streams.retire(id);
        releaseClosed(id);
      } finally {
        const chain = history.current.get(id);
        if (chain?.epoch === epoch) chain.mutating = false;
      }
    },
    [invalidateHistory, releaseClosed, streams],
  );
  const metadata = async (id: string, action: 'rename' | 'archive' | 'close', savedTitle = '') => {
    if (action === 'close') {
      await close(id);
      return;
    }
    let name: string | null = null;
    if (action === 'rename') {
      name = await ask({
        title: 'Rename session',
        input: {
          label: 'Name',
          value: store.get(id)?.session.title ?? savedTitle,
        },
        choices: ['Save'],
      });
      if (!name) return;
    }
    if (store.get(id) && !store.get(id)?.closed) {
      if (
        !(await ask({
          title: 'Close this session first?',
          message: 'Changing its catalog entry requires releasing active session control.',
          choices: ['Close and continue'],
        }))
      )
        return;
      await close(id);
    }
    await call('session_metadata', { id, name, archived: action === 'archive' ? true : null });
    if (store.get(id))
      update(id, (chat) => ({
        ...chat,
        session: {
          ...chat.session,
          ...(name ? { title: name } : {}),
          ...(action === 'archive' ? { archived: true } : {}),
        },
      }));
  };
  useEffect(() => () => store.dispose(), [store]);
  const fork = (id: string) => call('session_fork', { id });
  return { chats, store, register, update, action, close, loadHistory, metadata, revert, reloadEdit, fork };
}
