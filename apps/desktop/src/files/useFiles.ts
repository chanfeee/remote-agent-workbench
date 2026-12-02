import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { call, failure, listen, operationId } from '../bridge/client';
import { transferStore } from '../transfers/store';
import { overlaps, remotePath, within } from './context';
import type { EditorLocation } from '../bridge/editor';
import type { FileContext } from '../bridge/files';
import type { RemoteFileTarget } from './links';
import { readFile } from './preview';
import { FileTabs, fileKey, isText, type Buffer } from './tabs';
import { useFileWindows } from './useFileWindows';
export interface FileChange {
  path: string;
  diff: string;
  workspace?: string;
  source?: 'agent' | 'command';
}
interface RootConnection {
  server: string;
  task: Promise<FileContext>;
  pending: number;
}
export function useFiles() {
  const [store] = useState(() => new FileTabs(readFile));
  const windows = useFileWindows(store);
  const tabs = useSyncExternalStore(store.subscribe, store.snapshot);
  const commits = useRef(new Map<string, Promise<void>>());
  const revisionChecks = useRef(new Map<string, symbol>());
  const refreshTask = useRef<Promise<void> | null>(null);
  const [selected, setSelected] = useState<Record<string, string>>({});
  const [diff, setDiff] = useState<FileChange | null>(null);
  const update = store.update;
  const moving = useRef<{ server: string; paths: string[] } | null>(null);
  const roots = useRef(new Map<string, RootConnection>());
  const releaseRoot = useCallback(
    (key: string, entry: RootConnection, id: string) => {
      if (roots.current.get(key) !== entry || entry.pending || store.retainedContexts().has(id)) return;
      roots.current.delete(key);
      void call('file_context_close', { id }).catch(() => {
        /* Window shutdown also releases native contexts. */
      });
    },
    [store],
  );
  const withRoot = useCallback(
    async (server: string, root: string, use: (id: string) => void | Promise<void>) => {
      const key = fileKey(server, root, '');
      let entry = roots.current.get(key);
      if (!entry) {
        const task = call('file_context_open', { operationId: operationId(), server, path: root });
        entry = { server, task, pending: 0 };
        roots.current.set(key, entry);
      }
      entry.pending++;
      let context: FileContext | undefined;
      try {
        context = await entry.task;
        if (roots.current.get(key) !== entry) throw new Error('The file connection changed. Retry the operation.');
        return use(context.id);
      } finally {
        entry.pending--;
        if (context) releaseRoot(key, entry, context.id);
        else if (roots.current.get(key) === entry) roots.current.delete(key);
      }
    },
    [releaseRoot],
  );
  const invalidateServer = useCallback(
    (server: string, nextName = server) => {
      for (const [root, entry] of roots.current) {
        if (entry.server !== server) continue;
        roots.current.delete(root);
        void entry.task.then(
          (context) => call('file_context_close', { id: context.id }).catch(() => {}),
          () => {},
        );
      }
      const keys = store.invalidateServer(server, nextName);
      if (keys.size)
        setSelected((previous) =>
          Object.fromEntries(Object.entries(previous).map(([id, key]) => [id, keys.get(key) ?? key])),
        );
    },
    [store],
  );
  const relocate = useCallback(
    (server: string, source: string, destination: string) => {
      const keys = store.relocate(server, source, destination);
      setSelected((previous) =>
        Object.fromEntries(Object.entries(previous).map(([id, key]) => [id, keys.get(key) ?? key])),
      );
      return keys;
    },
    [store],
  );
  const bind = useCallback(
    async (key: string) => {
      store.assertWritable(key);
      const tab = store.get(key);
      if (!tab || tab.context) return;
      try {
        await withRoot(tab.server, tab.root, (id) => store.bind(key, id));
      } catch (error) {
        if (store.get(key) === tab) store.locationFailed(key, failure(error).message);
        throw error;
      }
    },
    [store, withRoot],
  );
  const retry = useCallback(
    async (key: string) => {
      const tab = store.get(key);
      if (tab?.pendingMove) key = relocate(tab.server, tab.pendingMove, tab.pendingMove).get(key) ?? key;
      await bind(key);
      await store.retry(key);
    },
    [bind, store, relocate],
  );
  useEffect(
    () =>
      listen((event) => {
        if (event.kind === 'server_invalidated') {
          invalidateServer(event.server, event.next_name ?? event.server);
          return;
        }
        if (event.kind !== 'file_relocated') return;
        const keys = relocate(event.server, event.source, event.destination);
        for (const key of keys.values())
          void retry(key).catch(() => {
            /* The tab retains its retry state and unsaved text. */
          });
      }),
    [invalidateServer, relocate, retry],
  );
  useEffect(() => {
    for (const [key, entry] of roots.current)
      void entry.task.then(
        (context) => releaseRoot(key, entry, context.id),
        () => {},
      );
  }, [tabs, releaseRoot]);
  useEffect(
    () => () => {
      for (const tab of store.snapshot()) store.close(tab.key);
      for (const { task } of roots.current.values())
        void task.then(
          (context) => call('file_context_close', { id: context.id }).catch(() => {}),
          () => {},
        );
      roots.current.clear();
    },
    [],
  );
  const move = async (context: FileContext, path: string, destination: string) => {
    const paths = [path, destination].map((p) => remotePath(context.path, p));
    store.assertCanMove(context.server, paths[0], paths[1]);
    if (moving.current) throw { message: 'Wait for the current move to finish.' };
    if (
      store
        .buffers()
        .some(
          (b) => b.server === context.server && b.saving && paths.some((p) => overlaps(p, remotePath(b.root, b.path))),
        ) ||
      transferStore
        .snapshot()
        .some(
          (t) =>
            t.active &&
            t.direction === 'upload' &&
            t.server === context.server &&
            paths.some((p) => overlaps(p, remotePath(t.workspace, t.destination))),
        )
    )
      throw { message: 'Wait for saves and uploads in these locations to finish.' };
    moving.current = { server: context.server, paths };
    try {
      await call('file_change', { context: context.id, change: { action: 'rename', path, destination } });
    } finally {
      moving.current = null;
    }
  };

  const select = useCallback((context: string, key: string) => {
    setSelected((previous) => ({ ...previous, [context]: key }));
    setDiff(null);
  }, []);
  const open = useCallback(
    (context: string, path: string, server: string, root: string, location?: EditorLocation) => {
      const key = fileKey(server, root, path);
      select(context, key);
      return store.open({ key, context, path, server, root, location });
    },
    [select, store],
  );
  const openTarget = useCallback(
    async (
      owner: Pick<FileContext, 'id' | 'path' | 'server'>,
      sourceContext: string,
      { root, path, external }: RemoteFileTarget,
      isCurrent: () => boolean = () => true,
    ) => {
      const { server } = owner;
      const key = fileKey(server, root, path);
      const owners = within(owner.path, remotePath(root, path)) ? undefined : [owner.path];
      const openIn = (context: string) => {
        if (!isCurrent()) return;
        select(owner.id, key);
        return store.open({ key, context, server, root, path, owners });
      };
      const existing = store.get(key);
      if (existing) await openIn(existing.context);
      else if (!external && sourceContext) await openIn(sourceContext);
      else if (isCurrent()) await withRoot(server, root, openIn);
    },
    [select, store, withRoot],
  );
  const write = useCallback(
    async (key: string, resolve = false) => {
      await bind(key);
      store.assertWritable(key);
      const buffer = store.buffer(key);
      if (!buffer || (buffer.text === buffer.original && !resolve)) return;
      if (
        moving.current?.server === buffer.server &&
        moving.current.paths.some((p) => overlaps(p, remotePath(buffer.root, buffer.path)))
      )
        throw { message: 'Wait for the move to finish before saving this file.' };
      if (transferStore.locked(buffer.server, buffer.root, buffer.path))
        throw { message: 'Wait for the upload to finish before saving this file.' };
      update(key, { saving: true });
      const stillBound = () => store.buffer(key)?.context === buffer.context;
      try {
        const revision = await call('file_write', {
          context: buffer.context,
          path: buffer.path,
          text: buffer.text,
          revision: resolve ? (buffer.conflict ?? buffer.remoteChange)?.revision : buffer.revision,
        });
        if (stillBound())
          update(key, {
            revision,
            original: buffer.text,
            conflict: undefined,
            remoteChange: undefined,
            refreshError: undefined,
          });
      } catch (error) {
        if (stillBound() && failure(error).code === 'FILE_CONFLICT') {
          const remote = await call('file_read', { context: buffer.context, path: buffer.path });
          if (stillBound()) update(key, { conflict: remote, remoteChange: remote });
        }
        throw error;
      } finally {
        if (stillBound()) update(key, { saving: false });
      }
    },
    [store, update, bind],
  );
  const save = useCallback(
    async (key: string, resolve = false) => {
      const previous = commits.current.get(key);
      const next = (async () => {
        if (previous) await previous;
        await write(key, resolve);
      })();
      commits.current.set(key, next);
      try {
        await next;
      } finally {
        if (commits.current.get(key) === next) commits.current.delete(key);
      }
    },
    [write],
  );
  const get = store.buffer;
  const all = store.buffers;
  const discard = useCallback(
    (key: string) => {
      const buffer = store.buffer(key);
      const remote = buffer?.conflict ?? buffer?.remoteChange;
      if (remote && !buffer?.saving && !buffer?.pendingMove)
        update(key, {
          ...remote,
          original: remote.text,
          conflict: undefined,
          remoteChange: undefined,
          refreshError: undefined,
        });
    },
    [store, update],
  );
  const close = useCallback(
    (key: string) => {
      revisionChecks.current.delete(key);
      store.close(key);
    },
    [store],
  );
  const checkRevision = useCallback(
    async (buffer: Buffer) => {
      const { key, context, path, revision } = buffer;
      if (!context || buffer.pendingMove || buffer.saving || buffer.transferring) return;
      const token = Symbol(key);
      revisionChecks.current.set(key, token);
      const current = () => {
        const latest = store.buffer(key);
        if (
          revisionChecks.current.get(key) !== token ||
          latest?.context !== context ||
          latest.revision !== revision ||
          latest.saving ||
          latest.transferring ||
          latest.pendingMove
        )
          return;
        return latest;
      };
      try {
        const remote = await call('file_read', { context, path });
        const latest = current();
        if (!latest) return;
        if (remote.revision === revision) {
          if (latest.remoteChange || latest.conflict || latest.refreshError)
            update(key, { remoteChange: undefined, conflict: undefined, refreshError: undefined });
        } else if (latest.text === latest.original) {
          update(key, {
            ...remote,
            original: remote.text,
            remoteChange: undefined,
            conflict: undefined,
            refreshError: undefined,
          });
        } else if (latest.remoteChange?.revision !== remote.revision || latest.refreshError) {
          update(key, {
            remoteChange: remote,
            conflict: latest.conflict ? remote : undefined,
            refreshError: undefined,
          });
        }
      } catch (error) {
        if (current()) update(key, { refreshError: failure(error).message });
      } finally {
        if (revisionChecks.current.get(key) === token) revisionChecks.current.delete(key);
      }
    },
    [store, update],
  );
  const refresh = useCallback(() => {
    if (refreshTask.current) return;
    refreshTask.current = (async () => {
      for (const { key } of store.buffers()) {
        const buffer = store.buffer(key);
        if (buffer) await checkRevision(buffer);
      }
    })().finally(() => {
      refreshTask.current = null;
    });
  }, [store, checkRevision]);
  useEffect(() => {
    window.addEventListener('focus', refresh);
    return () => window.removeEventListener('focus', refresh);
  }, [refresh]);
  useEffect(
    () =>
      listen((event) => {
        if (event.kind !== 'transfer') return;
        const t = event.transfer;
        if (t.active || t.direction !== 'upload') return;
        for (const tab of store.snapshot()) {
          if (
            tab.status === 'ready' &&
            !isText(tab) &&
            tab.server === t.server &&
            !tab.pendingMove &&
            !tab.transferring &&
            within(remotePath(t.workspace, t.destination), remotePath(tab.root, tab.path))
          )
            void store.retry(tab.key);
        }
        for (const buffer of store.buffers()) {
          if (
            buffer.server === t.server &&
            within(remotePath(t.workspace, t.destination), remotePath(buffer.root, buffer.path))
          )
            void checkRevision(buffer);
        }
      }),
    [store, checkRevision],
  );
  return {
    ...windows,
    adopt: store.adopt,
    get,
    all,
    discard,
    tabs,
    allTabs: store.snapshot,
    retry,
    refresh,
    move,
    selected,
    diff,
    setDiff,
    update,
    open,
    openTarget,
    save,
    close,
    select,
    retainedContexts: store.retainedContexts,
    invalidateServer,
    setPreviewView: store.setPreviewView,
  };
}
