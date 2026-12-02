import { GitBranch } from 'lucide-react';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { call, listen, operationId } from '../bridge/client';
import type { FileContext } from '../bridge/files';
import type { Server } from '../bridge/types';
import { GitChanges, GitPatch, type GitSelection } from '../files/GitChanges';
import {
  forgetGitRepositoryServer,
  gitEndpointKey,
  gitOriginKey,
  gitRepositoryChoice,
  readGitRepositories,
  readLegacyGitRepository,
  resolveGitRepository,
  writeGitRepositories,
  type RepositoryChoices,
} from '../files/gitRepositories';
import { useDirectoryFiles } from '../files/useDirectoryFiles';
import type { useFiles } from '../files/useFiles';
import { useI18n } from '../i18n';
import { WorkspaceDialog } from '../navigation/WorkspaceDialog';
import { IconButton } from '../ui/controls';
import { ResizeHandle } from '../ui/ResizeHandle';
import styles from './App.module.css';
import type { useApplication } from './useApplication';
import type { useNavigation } from './useNavigation';

export function useGitSidebar(
  app: Pick<ReturnType<typeof useApplication>, 'catalog' | 'preferences' | 'changePreferences' | 'refresh' | 'report'>,
  nav: Pick<
    ReturnType<typeof useNavigation>,
    | 'opening'
    | 'target'
    | 'selected'
    | 'draftKey'
    | 'fileContext'
    | 'fileLoading'
    | 'fileError'
    | 'retryFiles'
    | 'serverHome'
  >,
  files: Pick<ReturnType<typeof useFiles>, 'tabs' | 'retainedContexts' | 'openTarget'>,
) {
  const { t } = useI18n();
  const prefs = app.preferences;
  const { refresh, report } = app;
  const { servers, workspaces } = app.catalog;
  const [gitEnabled, setGitEnabled] = useState(false);
  const [choices, setChoices] = useState(() => readGitRepositories(localStorage));
  const [selected, setSelected] = useState<{ view: string; selection: GitSelection } | null>(null);
  const [picker, setPicker] = useState<{
    view: string;
    serverId: string;
    path: string;
    focusServer?: boolean;
  } | null>(null);
  const [blocked, setBlocked] = useState<ReadonlySet<string>>(() => new Set());
  const invalidating = useRef(new Map<string, symbol>());
  const origin = nav.opening?.target ?? nav.target;
  const originServer = servers.find((server) =>
    origin ? server.name === origin.server : server.id === nav.serverHome?.id,
  );
  const originServerId = originServer?.id;
  const originPath = origin?.path ?? (nav.serverHome ? '/' : undefined);
  const scope = gitOriginKey(originServer, originPath);
  const view = JSON.stringify([scope, origin?.server, nav.opening?.id, nav.selected, nav.draftKey]);
  const navContext = nav.opening ? null : nav.fileContext;
  const gitVisible = gitEnabled && prefs.sidebar_visible;
  const saved = origin && !originServer ? null : resolveGitRepository(choices[scope], servers);
  const repository = saved ?? (originServer && originPath ? { server: originServer, path: originPath } : null);
  const repoBlocked = Boolean(
    (repository && blocked.has(repository.server.id)) || (originServer && blocked.has(originServer.id)),
  );
  const repoIdentity = repository ? JSON.stringify([repository.server.id, gitEndpointKey(repository.server)]) : null;
  const currentDirectory = repository && navContext?.server === repository.server.name ? navContext : null;
  const borrowContext = currentDirectory && (!saved || currentDirectory.path === repository?.path);
  const gitFiles = useDirectoryFiles(
    gitVisible && !repoBlocked && saved && !borrowContext ? { server: saved.server.name, path: saved.path } : null,
    files,
    report,
    repoIdentity ?? undefined,
  );
  const gitContext =
    gitVisible && !repoBlocked ? (saved && !borrowContext ? gitFiles.context : currentDirectory) : null;
  const gitPath = gitContext?.path ?? repository?.path;
  const reportView = JSON.stringify([view, repoIdentity, repository?.server.name, gitPath, gitContext?.id]);
  const activeSelection = gitContext && selected?.view === reportView ? selected.selection : null;
  const fileView = useRef(reportView);
  useLayoutEffect(() => {
    fileView.current = reportView;
    setSelected((current) => (current?.view === reportView ? current : null));
  }, [reportView]);
  useEffect(() => setPicker((current) => (current?.view === view ? current : null)), [view]);
  const remember = (update: (current: RepositoryChoices) => RepositoryChoices, replaceLegacy = false) => {
    const next = update(readGitRepositories(localStorage, choices));
    writeGitRepositories(localStorage, next, replaceLegacy);
    setChoices(next);
  };

  useEffect(() => {
    if (!prefs.sidebar_visible) {
      setGitEnabled(false);
      setSelected(null);
      setPicker(null);
    }
  }, [prefs.sidebar_visible]);
  useEffect(
    () =>
      listen((event) => {
        if (event.kind === 'catalog_changed' && invalidating.current.size > 0) {
          const pending = [...invalidating.current];
          void refresh(true).then(() => {
            for (const [id, token] of pending)
              if (invalidating.current.get(id) === token) invalidating.current.delete(id);
            setBlocked(new Set(invalidating.current.keys()));
          }, report);
        }
        if (event.kind !== 'server_invalidated') return;
        const id = event.server_id;
        invalidating.current.set(id, Symbol());
        setBlocked(new Set(invalidating.current.keys()));
        setPicker((open) => (open?.serverId === id ? null : open));
        setSelected((current) => (current?.selection.context.server === event.server ? null : current));
        if (event.endpoint_changed || event.next_name === null) {
          if (id === originServerId) {
            setGitEnabled(false);
            setPicker(null);
          }
          setChoices((current) => forgetGitRepositoryServer(current, id));
          writeGitRepositories(localStorage, forgetGitRepositoryServer(readGitRepositories(localStorage), id));
        }
      }),
    [originServerId, refresh, report],
  );

  const closeDiff = () => setSelected(null);
  const closeGit = () => {
    setGitEnabled(false);
    closeDiff();
    setPicker(null);
  };
  const pickerServer =
    gitVisible && picker?.view === view
      ? servers.find((server) => server.id === picker.serverId && !blocked.has(server.id))
      : undefined;
  const chooseRepository = () => {
    const available = servers.filter((server) => !blocked.has(server.id));
    const legacy = saved ? null : readLegacyGitRepository(localStorage, available);
    const initial = legacy ?? (repoBlocked ? null : repository);
    const server = initial?.server ?? available[0];
    if (server) setPicker({ view, serverId: server.id, path: initial?.path ?? '/' });
  };
  const useCurrent = () => {
    remember((current) => Object.fromEntries(Object.entries(current).filter(([key]) => key !== scope)), true);
    closeDiff();
    setPicker(null);
  };
  const selectRepository = (server: Server, path: string) => {
    if (invalidating.current.has(server.id) || (originServer && invalidating.current.has(originServer.id))) return;
    const choice = gitRepositoryChoice(originServer, server, path);
    remember((current) => ({ ...current, [scope]: choice }), true);
    closeDiff();
    setPicker(null);
  };
  const inline = Boolean(navContext && gitContext?.server === navContext.server);
  const openGitFile = (context: FileContext, path: string) => {
    if (!repository || invalidating.current.has(repository.server.id) || fileView.current !== reportView) return;
    if (navContext && inline) {
      closeDiff();
      app.changePreferences({ editor_visible: true });
      void files
        .openTarget(navContext, context.id, { root: context.path, path, external: false }, () => {
          return fileView.current === reportView && !invalidating.current.has(repository.server.id);
        })
        .catch(report);
      return;
    }
    // The native content window validates this document against the repository's file lease.
    void call('new_window', {
      target: {
        kind: 'file',
        context: context.id,
        transfer: operationId(),
        document: { kind: 'preview', server: context.server, root: context.path, path },
      },
    }).catch(report);
  };

  return {
    button: (
      <IconButton
        label={t('Workspace Git Changes')}
        aria-pressed={gitVisible}
        disabled={!gitVisible && servers.length === 0}
        onClick={() => {
          if (gitVisible) closeGit();
          else {
            setChoices(readGitRepositories(localStorage, choices));
            setGitEnabled(true);
            if (!prefs.sidebar_visible) app.changePreferences({ sidebar_visible: true });
          }
        }}
      >
        <GitBranch size={16} />
      </IconButton>
    ),
    sidebar: gitVisible ? (
      <GitChanges
        key={reportView}
        context={gitContext}
        server={repository?.server.name}
        path={gitPath}
        workspace={origin ?? undefined}
        activeServer={originServer?.name}
        override={Boolean(saved)}
        busy={
          repoBlocked || Boolean(nav.opening && !saved) || (saved && !borrowContext ? gitFiles.busy : nav.fileLoading)
        }
        connectionError={repoBlocked || nav.opening ? '' : saved && !borrowContext ? gitFiles.error : nav.fileError}
        selected={activeSelection}
        onSelect={(selection) => setSelected(selection ? { view: reportView, selection } : null)}
        onChoose={
          (!originServer || !blocked.has(originServer.id)) && servers.some((server) => !blocked.has(server.id))
            ? chooseRepository
            : undefined
        }
        onReconnect={saved && !borrowContext ? gitFiles.retry : nav.retryFiles}
        onUseWorkspace={saved && originServer && originPath && !blocked.has(originServer.id) ? useCurrent : undefined}
        onClose={closeGit}
      />
    ) : undefined,
    patch: activeSelection ? (
      <>
        <ResizeHandle
          axis="x"
          reverse
          label={t('Resize Git diff')}
          value={prefs.editor_width}
          min={280}
          max={1000}
          onChange={(editor_width) => app.changePreferences({ editor_width })}
        />
        <aside className={styles.editor} style={{ width: prefs.editor_width }}>
          <GitPatch
            key={JSON.stringify([reportView, activeSelection.file.path, activeSelection.group])}
            selection={activeSelection}
            onOpen={openGitFile}
            openInWindow={!inline}
            onClose={closeDiff}
          />
        </aside>
      </>
    ) : null,
    picker: pickerServer && picker && (
      <WorkspaceDialog
        key={JSON.stringify([view, pickerServer.id, gitEndpointKey(pickerServer)])}
        server={pickerServer}
        initialPath={picker.path}
        repository={{
          servers: servers.filter((server) => !blocked.has(server.id)),
          workspaces: workspaces.filter((workspace) => workspace.server_id === pickerServer.id),
          focusServer: picker.focusServer,
          onServerChange: (serverId) => {
            setPicker({
              view,
              serverId,
              path: repository?.server.id === serverId ? repository.path : '/',
              focusServer: true,
            });
          },
          onUseCurrent: saved && originServer ? useCurrent : undefined,
        }}
        onClose={() => setPicker(null)}
        onOpen={async (_server, path) => selectRepository(pickerServer, path)}
      />
    ),
    closeDiff,
  };
}
