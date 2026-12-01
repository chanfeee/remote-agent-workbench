import { GitBranch } from 'lucide-react';
import { useEffect, useState } from 'react';
import { listen } from '../bridge/client';
import type { FileContext, WorkspaceTarget } from '../bridge/files';
import { GitChanges, GitPatch, type GitSelection } from '../files/GitChanges';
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
  app: Pick<ReturnType<typeof useApplication>, 'preferences' | 'changePreferences' | 'report'>,
  nav: Pick<
    ReturnType<typeof useNavigation>,
    'opening' | 'target' | 'fileContext' | 'fileLoading' | 'fileError' | 'retryFiles' | 'serverHome'
  >,
  files: Pick<ReturnType<typeof useFiles>, 'tabs' | 'retainedContexts' | 'openTarget'>,
) {
  const { t } = useI18n();
  const prefs = app.preferences;
  const conversationTarget = nav.opening?.target ?? nav.target;
  const [gitEnabled, setGitEnabled] = useState(false);
  const [gitTarget, setGitTarget] = useState<WorkspaceTarget | null>(null);
  const [gitSelection, setGitSelection] = useState<GitSelection | null>(null);
  const [choosingGit, setChoosingGit] = useState(false);
  const gitServer = nav.fileContext?.server ?? nav.serverHome?.name ?? conversationTarget?.server;
  const gitVisible = gitEnabled && prefs.sidebar_visible && Boolean(gitServer);
  const chosenRepo = gitVisible && gitTarget?.server === gitServer ? gitTarget : null;
  const gitFiles = useDirectoryFiles(chosenRepo, files, app.report);
  const gitContext = gitVisible ? (chosenRepo ? gitFiles.context : nav.fileContext) : null;
  const gitPath = gitContext?.path ?? chosenRepo?.path ?? conversationTarget?.path;
  const activeGitSelection = gitContext && gitSelection?.context.id === gitContext.id ? gitSelection : null;
  useEffect(() => setGitSelection(null), [gitContext?.id]);
  useEffect(() => {
    setGitTarget(null);
    setChoosingGit(false);
  }, [gitServer]);
  useEffect(() => {
    if (!prefs.sidebar_visible) {
      setGitEnabled(false);
      setGitTarget(null);
      setChoosingGit(false);
    }
  }, [prefs.sidebar_visible]);
  useEffect(
    () =>
      listen((event) => {
        if (event.kind === 'server_invalidated' && event.server === gitServer) {
          setGitTarget(null);
          setGitSelection(null);
          setChoosingGit(false);
        }
      }),
    [gitServer],
  );
  const closeGit = () => {
    setGitEnabled(false);
    setGitTarget(null);
    setGitSelection(null);
    setChoosingGit(false);
  };
  const openGitFile = (context: FileContext, path: string) => {
    if (!nav.fileContext) return;
    setGitSelection(null);
    app.changePreferences({ editor_visible: true });
    void files.openTarget(nav.fileContext, context.id, { root: context.path, path, external: false }).catch(app.report);
  };
  return {
    button: (
      <IconButton
        label={t('Workspace Git Changes')}
        aria-pressed={gitVisible}
        disabled={!gitServer}
        onClick={() => {
          if (gitVisible) closeGit();
          else {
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
        key={gitContext?.id ?? gitPath}
        context={gitContext}
        path={gitPath}
        busy={chosenRepo ? gitFiles.busy : nav.fileLoading}
        connectionError={chosenRepo ? gitFiles.error : nav.fileError}
        selected={activeGitSelection}
        onSelect={setGitSelection}
        onChoose={() => setChoosingGit(true)}
        onReconnect={chosenRepo ? gitFiles.retry : nav.retryFiles}
        onClose={closeGit}
      />
    ) : undefined,
    patch: activeGitSelection ? (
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
            selection={activeGitSelection}
            onOpen={nav.fileContext ? openGitFile : undefined}
            onClose={() => setGitSelection(null)}
          />
        </aside>
      </>
    ) : null,
    picker: gitVisible && choosingGit && gitServer && (
      <WorkspaceDialog
        key={gitServer}
        server={{ name: gitServer }}
        initialPath={gitPath}
        chooseRepository
        onClose={() => setChoosingGit(false)}
        onOpen={async (server, path) => {
          setGitSelection(null);
          setGitTarget({ server, path });
        }}
      />
    ),
    closeDiff: () => setGitSelection(null),
  };
}
