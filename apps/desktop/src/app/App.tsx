import { useSideChat } from '../chat/useSideChat';
import { useHostActions } from './HostActions';
import { useApprovalCommand } from '../chat/composer/useApprovalCommand';
import { IdeContextProvider } from '../chat/composer/ideContext';
import { useLocalizedDialog } from '../i18n/controls';
import { translate, useI18n } from '../i18n';
import { modifierKey } from '../bridge/platform';
import { Cable, ChevronDown, Info, PanelLeft, Terminal as TerminalIcon, X } from 'lucide-react';
import { Tooltip } from 'radix-ui';
import { useState } from 'react';
import type { Server } from '../bridge/types';
import { ConversationLoading } from '../chat/ConversationLoading';
import { preparePlanDraft } from '../chat/drafts/plan';
import { DraftChat } from '../chat/drafts/DraftChat';
import { SessionChat } from '../chat/SessionChat';
import type { SlashCommand, SlashCommandHandler } from '../chat/commands';
import { useChats } from '../chat/useChats';
import { useFileActions } from '../files/useFileActions';
import { useFiles } from '../files/useFiles';
import { WorkspaceTools } from '../files/WorkspaceTools';
import { JobsButton } from '../jobs/JobsButton';
import { WorkspaceDialog } from '../navigation/WorkspaceDialog';
import { WorkspacePicker } from '../navigation/WorkspacePicker';
import { WorktreeDialog } from '../navigation/WorktreeDialog';
import { Authentication } from '../settings/Authentication';
import { ServerDialog } from '../settings/ServerDialog';
import { SettingsDialog } from '../settings/SettingsDialog';
import { useTerminals } from '../terminal/useTerminals';
import { TransferButton } from '../transfers/TransferButton';
import { useTransfers } from '../transfers/useTransfers';
import { IconButton } from '../ui/controls';
import styles from './App.module.css';
import { EditorArea, EditorToggle, TerminalArea } from './ResourcePanels';
import { SessionHome } from './SessionHome';
import { Sidebar } from './Sidebar';
import { StatusBar } from './StatusBar';
import { useApplication } from './useApplication';
import { useNavigation } from './useNavigation';
import { useResourceActions } from './useResourceActions';
import { useWindowActions } from './useWindowActions';
import { useGitSidebar } from './useGitSidebar';
import { ContentWindow } from './ContentWindow';
import { EditorSkeleton } from '../files/FileLoading';

export default function App() {
  const { locale } = useI18n();
  const app = useApplication();
  if (!app.ready)
    return (
      <main className={styles.app}>
        <header className={styles.titlebar} data-tauri-drag-region />
        <EditorSkeleton />
        {app.error && <p role="alert">{translate(locale, app.error)}</p>}
      </main>
    );
  const target = app.startupTarget;
  if (target?.kind === 'file') return <ContentWindow app={app} target={target} />;
  return (
    <Tooltip.Provider delayDuration={400}>
      <WorkspaceApp app={app} />
    </Tooltip.Provider>
  );
}
function WorkspaceApp({
  app,
}: {
  app: Pick<
    ReturnType<typeof useApplication>,
    | 'ready'
    | 'startupTarget'
    | 'error'
    | 'setError'
    | 'configurationSync'
    | 'dismissConfigurationSync'
    | 'report'
    | 'catalog'
    | 'refresh'
    | 'refreshing'
    | 'preferences'
    | 'changePreferences'
    | 'dark'
    | 'prompts'
    | 'answer'
    | 'progress'
    | 'closeHandler'
  >;
}) {
  const { t, locale } = useI18n();
  const dialog = useLocalizedDialog();
  const chats = useChats(app.report, dialog.ask);
  const files = useFiles();
  const transfers = useTransfers(files, dialog.ask, app.report);
  const nav = useNavigation(app, chats, dialog, files);
  const [serverDialog, setServerDialog] = useState<Server | 'new' | null>(null);
  const [workspaceDialog, setWorkspaceDialog] = useState<Server | null>(null);
  const [worktreeDialog, setWorktreeDialog] = useState<{
    sessionId: string;
    server: string;
    initialParent: string;
  } | null>(null);
  const [settings, setSettings] = useState<'General' | 'MCP' | 'Updates' | 'Usage' | null>(null);
  const terminals = useTerminals({
    visible: app.preferences.terminal_visible,
    onVisibility: (terminal_visible) => app.changePreferences({ terminal_visible }),
  });
  const [picker, setPicker] = useState<'session' | 'terminal' | null>(null);
  const [fileRevision, setFileRevision] = useState(0);
  const fileActions = useFileActions(
    nav.fileContext,
    files,
    dialog.ask,
    () => app.changePreferences({ editor_visible: true }),
    () => setFileRevision((v) => v + 1),
  );
  const resources = useResourceActions(app, nav, chats, files, dialog.ask, terminals, fileActions);
  const selected = nav.selected ? chats.chats[nav.selected] : undefined;
  const side = useSideChat(nav.selected, chats, app.report);
  const selectedChat = nav.selected ? chats.store.get(nav.selected) : undefined;
  const hostActions = useHostActions(selected?.session.id ?? null, nav.fileContext?.id ?? null, app.report);
  const approval = useApprovalCommand(selected?.session.id ?? null);
  const prefs = app.preferences;
  const conversationTarget = nav.opening?.target ?? nav.target;
  const git = useGitSidebar(app, nav, files);
  const jobsServer = conversationTarget?.server ?? nav.fileContext?.server ?? nav.serverHome?.name;
  const conversationTitle = nav.opening
    ? (nav.opening.title ?? t('Conversation'))
    : (selected?.session.title ?? t('New conversation'));
  const headingLabel = prefs.conversation_header_collapsed
    ? t('Show conversation title')
    : t('Hide conversation title');
  app.closeHandler.current = () => {
    void resources.closeWindow();
  };
  const run = (promise: Promise<unknown>) => {
    void promise.catch(app.report);
  };
  const newSession = () => {
    if (conversationTarget) nav.newSession(conversationTarget.server, conversationTarget.path);
    else setPicker('session');
  };
  const composerCommands: SlashCommand[] = [
    ...hostActions.commands,
    ...approval.commands,
    ...(selected && !selected.closed && selected.environment.status === 'ready'
      ? [{ name: 'side', description: 'Open a temporary side chat', acceptsArgument: true }]
      : []),
    { name: 'project', description: 'Choose a project for new chats' },
    { name: 'mcp', description: 'Open MCP status for this workspace' },
    { name: 'usage', description: 'Open usage limits and context details' },
    ...(selected
      ? [
          { name: 'new', description: 'Start a blank chat in the same local workspace' },
          { name: 'fork', description: 'Copy this chat into a new local chat' },
          { name: 'rename', description: 'Rename this chat' },
          { name: 'archive', description: 'Archive this chat' },
          { name: 'pin', description: 'Pin or unpin this chat' },
        ]
      : []),
    ...(selectedChat &&
    !selectedChat.turn &&
    selectedChat.goal?.status !== 'active' &&
    selectedChat.environment.status === 'ready'
      ? [
          { name: 'compact', description: 'Compact this chat context' },
          { name: 'review', description: 'Review changes or compare against a base branch', acceptsArgument: true },
          { name: 'worktree', description: 'Create a worktree and continue in a new chat' },
        ]
      : []),
  ];
  const runComposerCommand: SlashCommandHandler = async (name, argument) => {
    if (approval.commands.some((command) => command.name === name)) {
      await approval.run(name, argument);
      return;
    }
    if (hostActions.commands.some((command) => command.name === name)) {
      await hostActions.run(name, argument);
      return;
    }
    if (name === 'side' && selected) {
      await side.open(selected.server, argument);
      return;
    }
    if (name === 'project') {
      setPicker('session');
      return;
    }
    if (name === 'mcp') {
      setSettings('MCP');
      return;
    }
    if (name === 'usage') {
      setSettings('Usage');
      return;
    }
    if (name === 'worktree' && selected && selectedChat) {
      setWorktreeDialog({
        sessionId: selected.session.id,
        server: selected.server,
        initialParent: selectedChat.session.cwd,
      });
      return;
    }
    if (!selected) return;
    if (name === 'new') {
      newSession();
    } else if (name === 'fork') {
      await nav.forkSession(selected.session.id);
    } else if (name === 'rename' || name === 'archive') {
      await chats.metadata(selected.session.id, name, selected.session.title);
    } else if (name === 'pin') {
      app.changePreferences(({ pinned_sessions }) => ({
        pinned_sessions: pinned_sessions.includes(selected.session.id)
          ? pinned_sessions.filter((id) => id !== selected.session.id)
          : [...pinned_sessions, selected.session.id],
      }));
    }
  };
  const toggleTerminal = () => {
    if (nav.opening) return;
    if (nav.fileContext) run(terminals.toggle(nav.fileContext));
    else if (nav.target) run(nav.connectFiles().then(terminals.open));
    else if (nav.serverHome) run(terminals.toggle({ server: nav.serverHome.name }));
    else setPicker('terminal');
  };
  useWindowActions(app, nav, fileActions, files, newSession, toggleTerminal, () => setSettings('General'));
  return (
    <IdeContextProvider
      scope={side.id ?? nav.selected ?? nav.draftKey}
      workspace={nav.fileContext?.kind === 'workspace' ? nav.fileContext : null}
      files={files}
      visible={prefs.editor_visible}
    >
      <main className={styles.app}>
        <header className={styles.titlebar} data-tauri-drag-region>
          <div className={styles.trafficSpace} data-tauri-drag-region />
          <IconButton
            label={t('Toggle sidebar ({shortcut})', { shortcut: modifierKey + 'B' })}
            onClick={() => app.changePreferences({ sidebar_visible: !prefs.sidebar_visible })}
          >
            <PanelLeft size={17} />
          </IconButton>
          <span className={styles.product} data-tauri-drag-region>
            {import.meta.env.DEV && import.meta.env.VITE_REMOTE_CODEX_DEV === '1' ? 'RAW Dev' : 'RAW'}
          </span>
          <div className={styles.dragSpace} data-tauri-drag-region />
          <WorkspaceTools
            context={nav.fileContext}
            onOpen={(context, path) => {
              app.changePreferences({ editor_visible: true });
              run(files.open(context.id, path, context.server, context.path));
            }}
          />
          {git.button}
          <EditorToggle app={app} nav={nav} files={files} closeGitDiff={git.patch ? git.closeDiff : undefined} />
          <IconButton
            label={t('Toggle terminal ({shortcut})', { shortcut: modifierKey + '`' })}
            disabled={Boolean(nav.opening)}
            onClick={toggleTerminal}
          >
            <TerminalIcon size={17} />
          </IconButton>
        </header>
        <div className={styles.body}>
          {prefs.sidebar_visible && (
            <Sidebar
              app={app}
              nav={nav}
              fileActions={fileActions}
              resources={resources}
              chats={chats}
              files={files}
              fileRevision={fileRevision}
              transfers={transfers}
              gitChanges={git.sidebar}
              onForkSession={(id) => run(nav.forkSession(id))}
              onSettings={(tab = 'General') => setSettings(tab)}
              onAddServer={() => setServerDialog('new')}
              onEditServer={setServerDialog}
              onAddWorkspace={setWorkspaceDialog}
              onTerminal={(w) => run(nav.openWorkspace(w.server, w.path).then(terminals.open))}
            />
          )}
          <div className={styles.workspace}>
            {app.error && (
              <div className={styles.banner} role="alert">
                <Cable size={16} />
                <span>{translate(locale, app.error)}</span>
                <button onClick={() => setSettings('General')}>{t('Settings')}</button>
                <IconButton label={t('Dismiss error')} onClick={() => app.setError('')}>
                  <X size={14} />
                </IconButton>
              </div>
            )}
            {Object.values(app.configurationSync)
              .filter((notice) => !notice.dismissed)
              .map((notice) => {
                const failed =
                  notice.status === 'conflict' || notice.status === 'failed' || notice.status === 'unconfirmed';
                const server =
                  app.catalog.servers.find((server) => server.id === notice.server_id)?.name ?? notice.server;
                return (
                  <div
                    key={notice.server_id}
                    className={styles.banner}
                    role={failed ? 'alert' : 'status'}
                    aria-label={server}
                  >
                    {failed ? <Cable size={16} /> : <Info size={16} />}
                    <span>
                      <strong>{server}</strong> {translate(locale, notice.message)}
                      {notice.status === 'conflict' && <> {t('Revision {revision}', { revision: notice.revision })}</>}
                    </span>
                    <IconButton
                      label={t('Dismiss notice')}
                      onClick={() => app.dismissConfigurationSync(notice.server_id)}
                    >
                      <X size={14} />
                    </IconButton>
                  </div>
                );
              })}
            <div className={styles.content}>
              <div className={styles.chatColumn}>
                {(nav.opening || nav.selected || nav.draftKey) && (
                  <header
                    className={styles.workspaceToolbar}
                    aria-label={t('Conversation heading')}
                    data-collapsed={prefs.conversation_header_collapsed}
                  >
                    <button
                      type="button"
                      className={styles.headingToggle}
                      aria-expanded={!prefs.conversation_header_collapsed}
                      aria-label={headingLabel}
                      title={headingLabel}
                      onClick={() =>
                        app.changePreferences((previous) => ({
                          conversation_header_collapsed: !previous.conversation_header_collapsed,
                        }))
                      }
                    >
                      {prefs.conversation_header_collapsed ? (
                        <ChevronDown size={12} aria-hidden="true" />
                      ) : (
                        <span className={styles.context}>
                          <span title={conversationTitle}>{conversationTitle}</span>
                          <small
                            title={
                              conversationTarget ? `${conversationTarget.server} · ${conversationTarget.path}` : ''
                            }
                          >
                            {conversationTarget
                              ? `${conversationTarget.server} / ${conversationTarget.path.split('/').filter(Boolean).at(-1) ?? '/'}`
                              : t('Choose a workspace')}
                          </small>
                        </span>
                      )}
                    </button>
                  </header>
                )}
                {side.id && (
                  <div className="side-chat-bar" data-side-session-id={side.id}>
                    <strong>{t('Temporary side chat')}</strong>
                    {selected?.turn && <span>{t('Parent chat is working')}</span>}
                    <button onClick={() => run(side.close())}>{t('Return to parent chat')}</button>
                  </div>
                )}
                {nav.opening ? (
                  <ConversationLoading
                    opening={nav.opening}
                    onRetry={nav.retryOpening}
                    onTrustAndRetry={() => void nav.trustAndRetryOpening()}
                    onBack={nav.backFromOpening}
                  />
                ) : nav.draftKey ? (
                  <DraftChat
                    key={nav.draftKey}
                    draftKey={nav.draftKey}
                    store={nav.drafts}
                    submit={nav.submitDraft}
                    fileContext={nav.workspace?.id}
                    commands={composerCommands}
                    onCommand={runComposerCommand}
                  />
                ) : !nav.selected ? (
                  <SessionHome
                    catalog={app.catalog}
                    chats={chats.chats}
                    target={nav.target}
                    server={nav.serverHome}
                    onAddWorkspace={setWorkspaceDialog}
                    onWorkspace={(w) => run(nav.openWorkspace(w.server, w.path))}
                    ready={app.ready}
                    onNew={newSession}
                    onAddServer={() => setServerDialog('new')}
                    onOpen={(item) => run(nav.openSession(item.server, item.session.id, item.session.cwd))}
                  />
                ) : (
                  <SessionChat
                    id={side.id ?? nav.selected}
                    fileContext={nav.workspace?.id}
                    controller={chats}
                    onOpenFile={nav.openSessionFile}
                    commands={side.id ? [] : composerCommands}
                    onCommand={runComposerCommand}
                    onFreshPlan={async (chat, plan) => {
                      const { key, action } = preparePlanDraft(nav.drafts, chat, plan);
                      nav.newSession(chat.server, chat.session.cwd, key);
                      if (action) await nav.submitDraft(key, action);
                    }}
                    onResume={() => {
                      if (side.id) run(side.close());
                      else if (selected)
                        run(nav.openSession(selected.server, selected.session.id, selected.session.cwd));
                    }}
                    onDiff={(change) => {
                      git.closeDiff();
                      files.setDiff({ ...change, workspace: nav.workspace?.id });
                      app.changePreferences({ editor_visible: true });
                    }}
                    report={app.report}
                  />
                )}
              </div>
              {git.patch ?? <EditorArea app={app} nav={nav} files={files} fileActions={fileActions} />}
            </div>
            <TerminalArea app={app} nav={nav} terminals={terminals} />
            <StatusBar
              transfers={<TransferButton actions={transfers} report={app.report} />}
              jobs={
                <JobsButton
                  key={jobsServer}
                  server={jobsServer}
                  sessions={app.catalog.sessions}
                  ask={dialog.ask}
                  openSession={({ server, session }) => run(nav.openSession(server, session.id, session.cwd))}
                />
              }
              drafts={nav.drafts}
              draftKey={nav.draftKey}
              progress={app.progress}
              busy={nav.busy || nav.fileLoading}
              ready={app.ready}
              workspace={Boolean(nav.workspace)}
              serverFiles={nav.fileContext?.kind === 'server'}
              chat={nav.opening ? undefined : side.id ? chats.chats[side.id] : selected}
              openingPhase={nav.opening?.phase}
              openingError={nav.opening?.error}
              appError={app.error}
              fileError={nav.fileError}
              authenticating={app.prompts.length > 0}
              ask={dialog.ask}
              sessionAction={(id, action) => chats.action(id, action)}
              report={app.report}
            />
          </div>
        </div>
        {git.picker}
        {serverDialog && (
          <ServerDialog
            server={serverDialog === 'new' ? null : serverDialog}
            onClose={() => setServerDialog(null)}
            onServerChanged={nav.invalidateServer}
            onSaved={() => {
              setServerDialog(null);
              run(app.refresh());
            }}
          />
        )}
        {workspaceDialog && (
          <WorkspaceDialog
            server={workspaceDialog}
            onClose={() => setWorkspaceDialog(null)}
            onOpen={nav.openWorkspace}
          />
        )}
        {worktreeDialog && (
          <WorktreeDialog
            sessionId={worktreeDialog.sessionId}
            server={worktreeDialog.server}
            initialParent={worktreeDialog.initialParent}
            onClose={() => setWorktreeDialog(null)}
            onCreated={({ path }) => {
              const { server } = worktreeDialog;
              setWorktreeDialog(null);
              nav.newSession(server, path);
            }}
          />
        )}
        {settings && (
          <SettingsDialog
            initialTab={settings}
            preferences={prefs}
            catalog={app.catalog}
            server={nav.workspace?.server ?? nav.target?.server ?? nav.serverHome?.name ?? null}
            workspace={nav.workspace}
            session={nav.selected}
            onPreferences={app.changePreferences}
            onClose={() => setSettings(null)}
          />
        )}
        {picker && (
          <WorkspacePicker
            catalog={app.catalog}
            server={nav.serverHome}
            onClose={() => setPicker(null)}
            onAdd={(server) => {
              setPicker(null);
              if (server) setWorkspaceDialog(server);
              else setServerDialog('new');
            }}
            onSelect={async (w) => {
              if (picker === 'session') nav.newSession(w.server, w.path);
              else await terminals.open(await nav.openWorkspace(w.server, w.path));
            }}
          />
        )}
        {dialog.dialog}
        {hostActions.dialog}
        {approval.dialog}
        {app.prompts[0] && <Authentication key={app.prompts[0].id} request={app.prompts[0]} onAnswer={app.answer} />}
      </main>
    </IdeContextProvider>
  );
}
