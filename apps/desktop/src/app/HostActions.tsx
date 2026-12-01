import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { FormEvent, ReactNode } from 'react';
import { call, failure } from '../bridge/client';
import type { HostAction, HostCatalog, HostCommandName, HostMode, HostResult } from '../bridge/composerHost';
import type { SlashCommand, SlashCommandHandler } from '../chat/commands';
import { useI18n, type Message } from '../i18n';
import { ErrorText, Modal } from '../ui/controls';
import styles from './HostActions.module.css';

type Scope = { sessionId: string | null; context: string | null };
type ActiveChat = { handle: string; scope: Scope };
type MessageEntry = { role: 'user' | 'assistant'; text: string };
type Panel =
  | { kind: 'environment'; launchCloud: boolean }
  | { kind: 'project' }
  | { kind: 'chat'; mode: HostMode; opening: boolean };

const emptyCatalog: HostCatalog = { commands: [], environments: [], projects: [] };
const commandDescriptions: Record<HostCommandName, Message> = {
  chat: 'Open a host chat',
  local: 'Open a chat with a local project',
  cloud: 'Open a chat in the selected cloud environment',
  'cloud-environment': 'Choose a cloud environment',
  pet: 'Toggle your host pet',
};

export function useHostActions(
  sessionId: string | null,
  context: string | null,
  report: (error: unknown) => void,
): { commands: SlashCommand[]; run: SlashCommandHandler; dialog: ReactNode } {
  const { t } = useI18n();
  const [catalog, setCatalog] = useState<HostCatalog>(emptyCatalog);
  const [selectedEnvironment, setSelectedEnvironment] = useState<string | null>(null);
  const [environmentDraft, setEnvironmentDraft] = useState<string | null>(null);
  const [selectedProject, setSelectedProject] = useState<string | null>(null);
  const [panel, setPanel] = useState<Panel | null>(null);
  const [messages, setMessages] = useState<MessageEntry[]>([]);
  const [input, setInput] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const [catalogError, setCatalogError] = useState('');
  const activeChat = useRef<ActiveChat | null>(null);
  const scope: Scope = { sessionId, context };
  const scopeRef = useRef(scope);
  scopeRef.current = scope;
  const reportRef = useRef(report);
  reportRef.current = report;
  const generation = useRef(0);

  const closeHandle = useCallback((chat: ActiveChat) => {
    const request: HostAction = { action: 'close', chat: chat.handle };
    return call('host_action', { ...chat.scope, request });
  }, []);

  useEffect(() => {
    const current = ++generation.current;
    const capturedScope = { sessionId, context };
    setCatalog(emptyCatalog);
    setCatalogError('');
    setSelectedEnvironment(null);
    setEnvironmentDraft(null);
    setSelectedProject(null);
    setPanel(null);
    setMessages([]);
    setInput('');
    setBusy(false);
    setError('');
    setNotice('');

    void call('host_catalog', capturedScope).then(
      (next) => {
        if (generation.current !== current) return;
        setCatalog(next);
        if (next.projects.length === 1) setSelectedProject(next.projects[0].id);
      },
      (cause) => {
        if (generation.current === current) setCatalogError(failure(cause).message);
      },
    );

    return () => {
      if (generation.current === current) generation.current++;
      const oldChat = activeChat.current;
      if (
        oldChat &&
        oldChat.scope.sessionId === capturedScope.sessionId &&
        oldChat.scope.context === capturedScope.context
      ) {
        activeChat.current = null;
        void closeHandle(oldChat).catch((cause) => reportRef.current(cause));
      }
    };
  }, [sessionId, context, closeHandle]);

  const commandAvailable = useCallback((name: HostCommandName) => catalog.commands.includes(name), [catalog.commands]);

  const openHostChat = useCallback(
    async (mode: HostMode, target?: string) => {
      const name: HostCommandName = mode;
      if (!commandAvailable(name)) return;
      const capturedScope = { ...scopeRef.current };
      const current = generation.current;
      setPanel({ kind: 'chat', mode, opening: true });
      setMessages([]);
      setError('');
      setBusy(true);
      try {
        const request: HostAction = { action: 'open', mode, ...(target ? { target } : {}) };
        const opened: HostResult = await call('host_action', { ...capturedScope, request });
        if (
          generation.current !== current ||
          scopeRef.current.sessionId !== capturedScope.sessionId ||
          scopeRef.current.context !== capturedScope.context
        ) {
          if (opened.chat) await closeHandle({ handle: opened.chat, scope: capturedScope });
          return;
        }
        if (!opened.chat) throw new Error(t('The host did not return a chat handle.'));
        const handle = { handle: opened.chat, scope: capturedScope };
        activeChat.current = handle;
        setMessages(opened.text ? [{ role: 'assistant', text: opened.text }] : []);
        setPanel({ kind: 'chat', mode, opening: false });
      } catch (cause) {
        if (
          generation.current === current &&
          scopeRef.current.sessionId === capturedScope.sessionId &&
          scopeRef.current.context === capturedScope.context
        ) {
          setError(failure(cause).message);
          setPanel({ kind: 'chat', mode, opening: false });
        }
      } finally {
        if (generation.current === current) setBusy(false);
      }
    },
    [closeHandle, commandAvailable, t],
  );

  const chooseEnvironment = useCallback(
    (launchCloud: boolean) => {
      setEnvironmentDraft(selectedEnvironment);
      setError('');
      setPanel({ kind: 'environment', launchCloud });
    },
    [selectedEnvironment],
  );

  const run = useCallback<SlashCommandHandler>(
    async (name) => {
      if (busy || !catalog.commands.includes(name as HostCommandName)) return;
      const command = name as HostCommandName;
      setNotice('');
      setError('');
      if (command === 'cloud-environment') {
        chooseEnvironment(false);
        return;
      }
      if (command === 'cloud') {
        const environment = catalog.environments.find((item) => item.id === selectedEnvironment);
        if (!environment) {
          chooseEnvironment(true);
          return;
        }
        await openHostChat('cloud', environment.id);
        return;
      }
      if (command === 'local') {
        setPanel({ kind: 'project' });
        return;
      }
      if (command === 'chat') {
        await openHostChat('chat');
        return;
      }
      const capturedScope = { ...scopeRef.current };
      const current = generation.current;
      setBusy(true);
      try {
        const result = await call('host_action', { ...capturedScope, request: { action: 'pet' } });
        if (
          generation.current !== current ||
          scopeRef.current.sessionId !== capturedScope.sessionId ||
          scopeRef.current.context !== capturedScope.context
        )
          return;
        setNotice(
          result.text ||
            (result.awake === undefined
              ? t('Pet action completed.')
              : result.awake
                ? t('Your pet is awake.')
                : t('Your pet is resting.')),
        );
      } catch (cause) {
        if (generation.current === current) setError(failure(cause).message);
      } finally {
        if (generation.current === current) setBusy(false);
      }
    },
    [busy, catalog, chooseEnvironment, openHostChat, selectedEnvironment, t],
  );

  const send = useCallback(
    async (event: FormEvent) => {
      event.preventDefault();
      const text = input.trim();
      const chat = activeChat.current;
      if (!text || !chat || busy) return;
      setBusy(true);
      setError('');
      try {
        const request: HostAction = { action: 'send', chat: chat.handle, text };
        const result = await call('host_action', { ...chat.scope, request });
        if (activeChat.current?.handle !== chat.handle) return;
        setInput('');
        setMessages((previous) => [
          ...previous,
          { role: 'user', text },
          ...(result.text ? [{ role: 'assistant' as const, text: result.text }] : []),
        ]);
      } catch (cause) {
        if (activeChat.current?.handle === chat.handle) {
          setError(
            t('Could not confirm delivery. Your draft is preserved; inspect the host chat before retrying. {error}', {
              error: failure(cause).message,
            }),
          );
        }
      } finally {
        if (activeChat.current?.handle === chat.handle) setBusy(false);
      }
    },
    [busy, input, t],
  );

  const closePanel = useCallback(async () => {
    const chat = activeChat.current;
    if (!chat) {
      setPanel(null);
      setError('');
      return;
    }
    if (busy) return;
    const current = generation.current;
    activeChat.current = null;
    setBusy(true);
    setError('');
    try {
      await closeHandle(chat);
      if (generation.current === current) {
        setPanel(null);
        setMessages([]);
      }
    } catch (cause) {
      if (
        generation.current === current &&
        scopeRef.current.sessionId === chat.scope.sessionId &&
        scopeRef.current.context === chat.scope.context
      ) {
        activeChat.current = chat;
        setError(failure(cause).message);
      } else report(cause);
    } finally {
      if (generation.current === current) setBusy(false);
    }
  }, [busy, closeHandle, report]);

  const selectEnvironment = (launchCloud: boolean) => {
    const environment = catalog.environments.find((item) => item.id === environmentDraft);
    if (!environment) return;
    setSelectedEnvironment(environment.id);
    setNotice(t('Selected cloud environment: {name}', { name: environment.name }));
    setPanel(null);
    if (launchCloud) void openHostChat('cloud', environment.id);
  };

  const selectProject = () => {
    const project = catalog.projects.find((item) => item.id === selectedProject);
    if (!project) return;
    setPanel(null);
    void openHostChat('local', project.id);
  };

  const commands = useMemo(
    () =>
      catalog.commands.map((name) => ({
        name,
        description: t(commandDescriptions[name]),
      })),
    [catalog.commands, t],
  );

  const dialog = (
    <>
      {catalogError && (
        <p className="host-command-error" role="alert">
          {t('Host actions are unavailable: {error}', { error: catalogError })}
        </p>
      )}
      {notice && (
        <p className="host-command-notice" role="status">
          {notice}
        </p>
      )}
      {error && !panel && (
        <p className="host-command-error" role="alert">
          {error}
        </p>
      )}
      {panel?.kind === 'environment' && (
        <Modal
          title={t('Choose a cloud environment')}
          description={t('Choose the environment RAW should use for this cloud chat.')}
          onClose={() => setPanel(null)}
          closeLabel={t('Close')}
          closeDisabled={busy}
        >
          {catalog.environments.length ? (
            <fieldset className={styles.targetList} disabled={busy}>
              <legend>{t('Cloud environments')}</legend>
              {catalog.environments.map((environment) => (
                <label key={environment.id}>
                  <input
                    type="radio"
                    name="host-cloud-environment"
                    value={environment.id}
                    checked={environmentDraft === environment.id}
                    onChange={() => setEnvironmentDraft(environment.id)}
                  />
                  <span>{environment.name}</span>
                </label>
              ))}
            </fieldset>
          ) : (
            <p>{t('No cloud environments are available.')}</p>
          )}
          <ErrorText message={error} />
          <div className="actions">
            <button type="button" disabled={busy} onClick={() => setPanel(null)}>
              {t('Cancel')}
            </button>
            <button
              className="primary"
              type="button"
              disabled={busy || !environmentDraft}
              onClick={() => selectEnvironment(panel.launchCloud)}
            >
              {panel.launchCloud ? t('Open cloud chat') : t('Use environment')}
            </button>
          </div>
        </Modal>
      )}
      {panel?.kind === 'project' && (
        <Modal
          title={t('Choose a local project')}
          description={t('Select a host project for this local chat.')}
          onClose={() => setPanel(null)}
          closeLabel={t('Close')}
          closeDisabled={busy}
        >
          {catalog.projects.length ? (
            <fieldset className={styles.targetList} disabled={busy}>
              <legend>{t('Local projects')}</legend>
              {catalog.projects.map((project) => (
                <label key={project.id}>
                  <input
                    type="radio"
                    name="host-local-project"
                    value={project.id}
                    checked={selectedProject === project.id}
                    onChange={() => setSelectedProject(project.id)}
                  />
                  <span>{project.name}</span>
                </label>
              ))}
            </fieldset>
          ) : (
            <p>{t('No local projects are available.')}</p>
          )}
          <ErrorText message={error} />
          <div className="actions">
            <button type="button" disabled={busy} onClick={() => setPanel(null)}>
              {t('Cancel')}
            </button>
            <button
              className="primary"
              type="button"
              disabled={busy || !selectedProject || !catalog.projects.some((item) => item.id === selectedProject)}
              onClick={selectProject}
            >
              {t('Open local chat')}
            </button>
          </div>
        </Modal>
      )}
      {panel?.kind === 'chat' && (
        <Modal
          title={t('{mode} host chat', {
            mode: panel.mode === 'cloud' ? t('Cloud') : panel.mode === 'local' ? t('Local') : t('Chat'),
          })}
          description={t('Chat with the selected host environment.')}
          onClose={() => void closePanel()}
          closeLabel={t('Close')}
          closeDisabled={busy}
          wide
          className={styles.chatModal}
        >
          <ol className={styles.transcript} aria-label={t('Host chat transcript')} aria-live="polite">
            {messages.map((message, index) => (
              <li className={styles.message} key={`${index}-${message.role}`} data-role={message.role}>
                <strong>{message.role === 'user' ? t('You') : t('Host')}</strong>
                <p>{message.text}</p>
              </li>
            ))}
          </ol>
          {panel.opening && <p role="status">{t('Connecting…')}</p>}
          <ErrorText message={error} />
          <form className={styles.compose} onSubmit={(event) => void send(event)}>
            <textarea
              aria-label={t('Message host')}
              rows={3}
              value={input}
              onChange={(event) => setInput(event.target.value)}
              disabled={busy || panel.opening}
            />
            <div className="actions">
              <button type="button" disabled={busy} onClick={() => void closePanel()}>
                {t('Close chat')}
              </button>
              <button className="primary" type="submit" disabled={busy || panel.opening || !input.trim()}>
                {busy ? t('Sending…') : t('Send')}
              </button>
            </div>
          </form>
        </Modal>
      )}
    </>
  );

  return { commands, run, dialog };
}
