import type { SessionOpening } from '../chat/ConversationLoading';
import { useCallback, useEffect, useRef, useState } from 'react';
import { call, failure, listen, operationId } from '../bridge/client';
import type { CurrentWorkspace } from '../bridge/files';
import { DraftStore } from '../chat/drafts/store';
import { submitDraft, type DraftSubmission } from '../chat/drafts/submit';
import type { useChats } from '../chat/useChats';
import type { useFiles } from '../files/useFiles';
import { conversationFileTarget } from '../files/links';
import { useDirectoryFiles } from '../files/useDirectoryFiles';
import { workspaceAncestorKeys } from '../navigation/workspaceTree';
import type { useDialog } from '../ui/useDialog';
import { locationTarget, type NavigationLocation } from './navigationLocation';
import { attachOpenedSession, prepareSession, type Opened } from './sessionOpening';
import type { useApplication } from './useApplication';
import { useWorkspaceAccess } from './useWorkspaceAccess';
export function useNavigation(
  app: Pick<
    ReturnType<typeof useApplication>,
    'catalog' | 'ready' | 'startupTarget' | 'report' | 'setError' | 'changePreferences' | 'refresh'
  >,
  chats: Pick<
    ReturnType<typeof useChats>,
    'store' | 'chats' | 'register' | 'action' | 'update' | 'close' | 'loadHistory' | 'fork'
  >,
  dialog: Pick<ReturnType<typeof useDialog>, 'ask'>,
  files: Pick<ReturnType<typeof useFiles>, 'tabs' | 'retainedContexts' | 'openTarget' | 'invalidateServer'>,
) {
  const [drafts] = useState(() => new DraftStore());
  const [location, setLocation] = useState<NavigationLocation>({ kind: 'home' });
  const activeDraft = useRef<string | null>(null);
  const workspaces = useWorkspaceAccess(app);
  const connect = workspaces.connect;
  const target = locationTarget(location);
  const draftKey = location.kind === 'draft' ? location.key : null;
  const selected = location.kind === 'session' ? location.id : null;
  const serverHome =
    location.kind === 'server' ? (app.catalog.servers.find((s) => s.id === location.serverId) ?? null) : null;
  const currentView = useRef({ target, server: serverHome?.name, selected });
  currentView.current = { target, server: serverHome?.name, selected };
  const browsing = location.kind === 'directory';
  const directoryFiles = useDirectoryFiles(
    browsing ? target : serverHome ? { server: serverHome.name, path: '/' } : null,
    files,
    app.report,
  );
  const [busy, setBusy] = useState(false);
  // Keep the committed view intact underneath a pending navigation for Back/cancel.
  const [opening, setOpening] = useState<SessionOpening | null>(null);
  const selection = useRef(0);
  const connection = target && !browsing ? workspaces.get(target.server, target.path) : null;
  const workspace = connection?.value ?? null;
  const sessions = useRef(new Map<string, { server: string; task: Promise<Opened | null> }>());
  const forks = useRef(new Set<string>());
  const activate = (value: CurrentWorkspace, id: string | null) => {
    if (!workspaces.has(value)) return;
    activeDraft.current = null;
    setBusy(false);
    const target = { server: value.server, path: value.path };
    setLocation(id ? { kind: 'session', id, target } : { kind: 'workspace', target });
    const server = app.catalog.servers.find((s) => s.name === value.server);
    const keys = server ? workspaceAncestorKeys(server.id, value.path) : [];
    app.changePreferences((latest) => ({
      selected_workspace: [value.server, value.path],
      collapsed_nodes: latest.collapsed_nodes.filter((k) => !keys.includes(k)),
    }));
  };
  const openWorkspace = async (server: string, path: string) => {
    const epoch = ++selection.current;
    setOpening(null);
    setBusy(true);
    app.setError('');
    try {
      const value = await connect(server, path);
      if (epoch === selection.current) activate(value, null);
      return value;
    } finally {
      if (epoch === selection.current) setBusy(false);
    }
  };
  const allowTakeover = (id: string | null) => app.startupTarget?.kind !== 'session' || app.startupTarget.id !== id;
  const prepare = (server: string, resume: string | null, path: string) =>
    prepareSession(
      { connect, chats, dialog, refresh: app.refresh, report: app.report },
      server,
      resume,
      path,
      allowTakeover(resume),
    );
  const newSession = (server: string, path: string, key = drafts.ensure({ server, path })) => {
    ++selection.current;
    setOpening(null);
    const target = { server, path };
    activeDraft.current = key;
    setLocation({ kind: 'draft', key, target });
    setBusy(false);
    app.setError('');
    // The draft is usable immediately; file connection failures are shown in its file pane.
    void connect(server, path).catch(() => {});
    const record = app.catalog.servers.find((s) => s.name === server);
    const keys = record ? workspaceAncestorKeys(record.id, path) : [];
    app.changePreferences((latest) => ({
      selected_workspace: [server, path],
      collapsed_nodes: latest.collapsed_nodes.filter((key) => !keys.includes(key)),
    }));
  };
  const openSession = async (server: string, resume: string, path: string) => {
    const epoch = ++selection.current;
    const current = workspaces.get(server, path)?.value;
    const existing = chats.store.get(resume);
    if (current && existing && !existing.closed) {
      setOpening(null);
      activate(current, resume);
      if (!existing.historyReady) void chats.loadHistory(resume).catch(app.report);
      setBusy(false);
      return;
    }
    setBusy(true);
    app.setError('');
    setOpening({
      id: resume,
      target: { server, path },
      title:
        existing?.session.title ||
        app.catalog.sessions.find((item) => item.session.id === resume)?.session.title ||
        null,
      phase: 'opening',
      error: null,
    });
    const key = JSON.stringify([server, resume, path]);
    let entry = sessions.current.get(key);
    if (!entry) {
      const task = prepare(server, resume, path).finally(() => {
        if (sessions.current.get(key)?.task === task) sessions.current.delete(key);
      });
      entry = { server, task };
      sessions.current.set(key, entry);
    }
    try {
      const result = await entry.task;
      if (epoch === selection.current) {
        setOpening(null);
        if (result) activate(result.workspace, result.id);
      }
    } catch (error) {
      if (epoch !== selection.current) return;
      const issue = failure(error);
      if (issue.code === 'OPERATION_CANCELLED' || (issue.code === 'SESSION_FOCUSED' && allowTakeover(resume)))
        setOpening(null);
      else
        setOpening((current) =>
          current ? { ...current, phase: 'failed', error: issue.message, errorCode: issue.code } : current,
        );
    } finally {
      if (epoch === selection.current) setBusy(false);
    }
  };
  const forgetServer = (server: string, nextName: string | null) => {
    workspaces.forget(server);
    directoryFiles.invalidateServer(server);
    for (const [key, entry] of sessions.current) if (entry.server === server) sessions.current.delete(key);
    if (nextName === null) drafts.forget(server);
    const current = currentView.current;
    if (
      server !== nextName &&
      (current.target?.server === server || current.server === server || opening?.target.server === server)
    ) {
      currentView.current = { target: null, server: undefined, selected: null };
      goHome();
    }
  };
  const invalidateServer = (server: string, nextName = server) => {
    files.invalidateServer(server, nextName);
    forgetServer(server, nextName);
  };
  useEffect(() =>
    listen((event) => {
      if (event.kind === 'server_invalidated') forgetServer(event.server, event.next_name);
    }),
  );
  const trustAndRetryOpening = async () => {
    if (opening?.phase !== 'failed' || opening.errorCode !== 'REMOTE_IDENTITY_CHANGED') return;
    const epoch = ++selection.current;
    const { target, id } = opening;
    setOpening({ ...opening, phase: 'opening', error: null });
    try {
      // Trust closes the native file handles before verification, including on failure.
      await call('server_trust_identity', { name: target.server, operationId: operationId() }).finally(() =>
        invalidateServer(target.server),
      );
      await app.refresh(true);
      if (epoch === selection.current) await openSession(target.server, id, target.path);
    } catch (error) {
      if (epoch === selection.current) setOpening({ ...opening, error: failure(error).message });
    }
  };
  const forkSession = async (id: string) => {
    if (forks.current.has(id)) return;
    const source = chats.store.get(id);
    if (!source || source.closed) throw new Error('Open the source session before forking.');
    forks.current.add(id);
    const epoch = ++selection.current;
    setOpening(null);
    setBusy(true);
    app.setError('');
    try {
      const current = await connect(source.server, source.session.cwd);
      if (epoch !== selection.current) return;
      const fork = await chats.fork(id);
      attachOpenedSession({ chats, refresh: app.refresh, report: app.report }, fork, source.server);
      if (epoch === selection.current) activate(current, fork.session.id);
    } finally {
      forks.current.delete(id);
      if (epoch === selection.current) setBusy(false);
    }
  };
  const restored = useRef(false);
  useEffect(() => {
    if (!app.ready || restored.current) return;
    restored.current = true;
    const requested = app.startupTarget;
    if (requested?.kind === 'workspace') void openWorkspace(requested.server, requested.path).catch(app.report);
    if (requested?.kind === 'server') {
      const server = app.catalog.servers.find((s) => s.name === requested.server);
      if (server) goHome(server.id);
      else app.report('This server is no longer available.');
    }
    if (requested?.kind === 'session') {
      const entry = app.catalog.sessions.find((s) => s.session.id === requested.id);
      if (entry) void openSession(entry.server, requested.id, entry.session.cwd);
      else app.report('This session is no longer available.');
    }
  });
  const goHome = (serverId?: string) => {
    ++selection.current;
    activeDraft.current = null;
    setOpening(null);
    setBusy(false);
    setLocation(serverId ? { kind: 'server', serverId } : { kind: 'home' });
    app.setError('');
    app.changePreferences((latest) => ({
      selected_workspace: null,
      ...(serverId ? { files_collapsed: false } : {}),
      ...(serverId ? { collapsed_nodes: latest.collapsed_nodes.filter((id) => id !== serverId) } : {}),
    }));
  };
  useEffect(() => {
    if (
      app.ready &&
      ((location.kind === 'server' && !app.catalog.servers.some((s) => s.id === location.serverId)) ||
        (location.kind === 'directory' && !app.catalog.servers.some((s) => s.name === location.target.server)))
    )
      goHome();
  }, [app.ready, app.catalog.servers, location]);
  const { changePreferences } = app;
  const { openTarget } = files;
  // Keep unchanged conversation Markdown memoized across chat status updates.
  const openSessionFile = useCallback(
    async (id: string, href: string) => {
      if (location.kind !== 'session' || location.id !== id) return;
      const epoch = selection.current;
      const isCurrent = () => epoch === selection.current && currentView.current.selected === id;
      if (!isCurrent()) return;
      try {
        const context = await connect(location.target.server, location.target.path);
        if (!isCurrent()) return;
        const target = conversationFileTarget(href, context.path);
        changePreferences({ editor_visible: true });
        await openTarget(context, context.id, target, isCurrent);
      } catch (error) {
        if (isCurrent()) throw error;
      }
    },
    [changePreferences, connect, location, openTarget],
  );
  return {
    opening,
    trustAndRetryOpening,
    invalidateServer,
    backFromOpening: () => {
      ++selection.current;
      setOpening(null);
      setBusy(false);
    },
    retryOpening: () => {
      if (opening) void openSession(opening.target.server, opening.id, opening.target.path);
    },
    target,
    drafts,
    draftKey,
    newSession,
    forkSession,
    connectFiles: () => {
      if (browsing) return directoryFiles.connect();
      if (!target) return Promise.reject(new Error('Choose a workspace first.'));
      return connect(target.server, target.path);
    },
    openSessionFile,
    submitDraft: (key: string, action: DraftSubmission) => {
      if (activeDraft.current === key) setBusy(true);
      return submitDraft(
        drafts,
        key,
        action,
        (target) => prepare(target.server, null, target.path),
        chats,
        (opened) => {
          if (activeDraft.current === key) activate(opened.workspace, opened.id);
        },
      ).finally(() => {
        if (activeDraft.current === key) setBusy(false);
      });
    },
    workspace,
    fileContext: workspace ? { ...workspace, kind: 'workspace' as const } : directoryFiles.context,
    fileRoot:
      workspace?.path ?? directoryFiles.context?.path ?? target?.path ?? (location.kind === 'server' ? '/' : null),
    fileLoading:
      target && !browsing ? Boolean(connection && !connection.value && connection.error === null) : directoryFiles.busy,
    fileError: target && !browsing ? (connection?.error ?? '') : directoryFiles.error,
    retryFiles: () => {
      if (target && !browsing) void connect(target.server, target.path).catch(() => {});
      else directoryFiles.retry();
    },
    selected,
    busy: opening ? opening.phase !== 'failed' : busy,
    openWorkspace,
    openDirectory: (server: string, path: string) => {
      goHome();
      setLocation({ kind: 'directory', target: { server, path } });
      const record = app.catalog.servers.find((s) => s.name === server);
      const keys = record ? workspaceAncestorKeys(record.id, path) : [];
      app.changePreferences((latest) => ({
        files_collapsed: false,
        collapsed_nodes: latest.collapsed_nodes.filter((k) => !keys.includes(k)),
      }));
    },
    openSession,
    focusSession: (id: string) => {
      const chat = chats.chats[id];
      const saved = app.catalog.sessions.find((s) => s.session.id === id);
      if (chat || saved)
        void openSession(chat?.server ?? saved!.server, id, chat?.session.cwd ?? saved!.session.cwd).catch(app.report);
    },
    forgetWorkspace: (server: string, path?: string) => {
      drafts.forget(server, path);
      const current = currentView.current;
      if (
        (current.target?.server === server && (path === undefined || current.target.path === path)) ||
        (path === undefined && current.server === server)
      )
        goHome();
      directoryFiles.forget(server, path);
      workspaces.forget(server, path);
    },
    clear: () => goHome(),
    selectServer: (serverId: string) => {
      goHome(serverId);
    },
    serverHome,
  };
}
