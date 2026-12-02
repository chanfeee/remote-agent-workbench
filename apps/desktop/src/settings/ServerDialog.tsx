import { ErrorText } from '../i18n/controls';
import { useI18n } from '../i18n';
import { useEffect, useState } from 'react';
import { call, failure, operationId } from '../bridge/client';
import type { ConfigReport, Server } from '../bridge/types';
import { Modal } from '../ui/controls';
import { ServerAuthentication } from './ServerAuthentication';
import { SessionSyncSection } from './SessionSyncSection';
import { serverSettingsChanges, type ServerSettings } from './serverSettings';

function sshAddress({ endpoint }: Server): string {
  return endpoint.user ? `${endpoint.user}@${endpoint.host}` : endpoint.host;
}

export function ServerDialog({
  server: initialServer,
  onClose,
  onSaved,
  onServerChanged,
}: {
  server: Server | null;
  onClose: () => void;
  onSaved: () => void;
  onServerChanged?: (previousName: string, nextName: string) => void;
}) {
  const { t } = useI18n();
  const [server, setServer] = useState(initialServer);
  const savedAddress = server ? sshAddress(server) : '';
  const savedPort = server?.endpoint.port ?? null;
  const [name, setName] = useState(server?.name ?? '');
  const [address, setAddress] = useState(savedAddress);
  const [port, setPort] = useState(String(savedPort ?? ''));
  const windows = /^Win/i.test(navigator.platform);
  const [windowsSshTransport, setWindowsSshTransport] = useState<ServerSettings['windowsSshTransport']>('native');
  const [proxy, setProxy] = useState('');
  const [useProxy, setUseProxy] = useState(false);
  const [background, setBackground] = useState(true);
  const [retryAttempts, setRetryAttempts] = useState('10');
  const [executionMode, setExecutionMode] = useState<ServerSettings['executionMode']>('sandboxed');
  const [remoteCodexPath, setRemoteCodexPath] = useState('');
  const [syncSkills, setSyncSkills] = useState(false);
  const [serviceDataDir, setServiceDataDir] = useState('');
  const [sessionSyncEnabled, setSessionSyncEnabled] = useState(false);
  const [sessionSyncDir, setSessionSyncDir] = useState('');
  const [pending, setPending] = useState<'save' | 'trust' | null>(null);
  const [error, setError] = useState('');
  const [reboundSessions, setReboundSessions] = useState<number | null>(null);
  const [config, setConfig] = useState<ConfigReport | null>(null);
  const busy = pending !== null;
  useEffect(() => {
    if (initialServer)
      void call('server_config', { name: initialServer.name, updates: null, revision: null })
        .then((config) => {
          setConfig(config);
          const value = (key: string) => config.items.find((item) => item.key === key)?.value;
          setWindowsSshTransport(value('ssh.windows_transport') === 'openssh' ? 'openssh' : 'native');
          setUseProxy(value('proxy.mode') === 'custom');
          setProxy(String(value('env.https_proxy') ?? ''));
          setBackground(value('background') !== false);
          setRetryAttempts(String(value('reconnect.max_attempts') ?? 10));
          setExecutionMode(value('execution.mode') === 'unrestricted' ? 'unrestricted' : 'sandboxed');
          const path = value('execution.codex_path');
          setRemoteCodexPath(typeof path === 'string' && path !== 'auto' ? path : '');
          setSyncSkills(value('skills.sync') === true);
          const dataDir = value('service.data_dir');
          setServiceDataDir(typeof dataDir === 'string' && dataDir !== 'auto' ? dataDir : '');
          setSessionSyncEnabled(value('session_sync.enabled') === true);
          const syncDir = value('session_sync.dir');
          setSessionSyncDir(typeof syncDir === 'string' && syncDir !== 'auto' ? syncDir : '');
        })
        .catch((error) => setError(failure(error).message));
  }, [initialServer]);
  const submit = async () => {
    if (busy || (server && !config)) return;
    setPending('save');
    setError('');
    const settings = serverSettingsChanges(
      {
        windowsSshTransport,
        useProxy,
        proxy,
        background,
        retryAttempts,
        executionMode,
        remoteCodexPath,
        syncSkills,
        serviceDataDir,
        sessionSyncEnabled,
        sessionSyncDir,
      },
      config,
    );
    const nextPort = port === '' ? null : Number(port);
    try {
      if (server) {
        const nextName = name.trim();
        const nextAddress = address.trim();
        let updated = server;
        if (nextName !== server.name || nextAddress !== savedAddress || nextPort !== savedPort) {
          updated = await call('server_update', {
            name: server.name,
            nextName,
            address: nextAddress,
            port: nextPort,
          });
          onServerChanged?.(server.name, updated.name);
          setServer(updated);
          setName(updated.name);
          setAddress(sshAddress(updated));
          setPort(String(updated.endpoint.port ?? ''));
        }
        if (settings.length > 0)
          await call('server_config', {
            name: updated.name,
            updates: settings,
            revision: config?.saved_revision ?? null,
          });
      } else {
        await call('server_save', {
          operationId: operationId(),
          input: {
            name,
            address,
            port: nextPort,
            settings,
          },
        });
      }
      onSaved();
    } catch (error) {
      setError(failure(error).message);
    } finally {
      setPending(null);
    }
  };
  const trustIdentity = async () => {
    if (!server || busy) return;
    setPending('trust');
    setError('');
    setReboundSessions(null);
    try {
      const result = await call('server_trust_identity', { name: server.name, operationId: operationId() }).finally(
        () => onServerChanged?.(server.name, server.name),
      );
      setReboundSessions(result.rebound_sessions);
    } catch (error) {
      setError(failure(error).message);
    } finally {
      setPending(null);
    }
  };
  const savedSyncEnabled = config?.items.find((item) => item.key === 'session_sync.enabled')?.value === true;
  const savedSyncDir = config?.items.find((item) => item.key === 'session_sync.dir')?.value ?? 'auto';
  return (
    <Modal
      closeLabel={t('Close')}
      title={server ? t('Server settings · {server}', { server: server.name }) : t('Add server')}
      description={t('Connect a remote execution environment over SSH.')}
      onClose={onClose}
      closeDisabled={pending === 'trust'}
    >
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        <label className="field">
          <span>{t('Name')}</span>
          <input
            autoFocus
            required
            value={name}
            placeholder={t('development')}
            onChange={(event) => setName(event.target.value)}
          />
        </label>
        <div className="form-grid">
          <label className="field">
            <span>
              {t('SSH address')} <small>{t('Host alias or user@hostname')}</small>
            </span>
            <input
              required
              value={address}
              placeholder="user@hostname"
              onChange={(event) => setAddress(event.target.value)}
            />
          </label>
          <label className="field port">
            <span>
              {t('Port')} <small>{t('Optional')}</small>
            </span>
            <input
              type="number"
              min={1}
              max={65535}
              placeholder="22"
              value={port}
              onChange={(event) => setPort(event.target.value)}
            />
          </label>
        </div>
        {windows && (
          <label className="field">
            <span>{t('Windows SSH transport')}</span>
            <select
              value={windowsSshTransport}
              onChange={(event) => setWindowsSshTransport(event.target.value === 'openssh' ? 'openssh' : 'native')}
            >
              <option value="native">{t('Native Windows SSH (default)')}</option>
              <option value="openssh">{t('Windows OpenSSH (ssh.exe)')}</option>
            </select>
          </label>
        )}
        <ServerAuthentication
          key={`${savedAddress}:${savedPort}`}
          name={server?.name}
          target={address.trim()}
          mode={windows ? windowsSshTransport : 'unix'}
        />
        <label className="field">
          <span>{t('Default execution mode')}</span>
          <select
            value={executionMode}
            onChange={(event) => setExecutionMode(event.target.value === 'unrestricted' ? 'unrestricted' : 'sandboxed')}
          >
            <option value="sandboxed">{t('Sandboxed')}</option>
            <option value="unrestricted">{t('Full Access')}</option>
          </select>
        </label>
        <label className="field">
          <span>
            {t('Remote Codex executable')}{' '}
            <small>{t('Absolute path on the server. Leave blank for automatic installation.')}</small>
          </span>
          <input
            value={remoteCodexPath}
            placeholder="/home/user/.local/bin/codex"
            onChange={(event) => setRemoteCodexPath(event.target.value)}
          />
        </label>
        <label className="field">
          <span>
            {t('Remote service data directory')}{' '}
            <small>
              {t(
                'Optional private absolute path. Defaults to ~/.local/share/remote-codex. Shared cluster storage is supported.',
              )}
            </small>
          </span>
          <input
            value={serviceDataDir}
            placeholder="~/.local/share/remote-codex"
            onChange={(event) => setServiceDataDir(event.target.value)}
          />
        </label>
        <label className="check-field">
          <input type="checkbox" checked={syncSkills} onChange={(event) => setSyncSkills(event.target.checked)} />
          {t('Sync local Codex Skills to this server')}
        </label>
        <label className="check-field">
          <input
            type="checkbox"
            checked={sessionSyncEnabled}
            onChange={(event) => setSessionSyncEnabled(event.target.checked)}
          />
          {t('Enable cross-machine session sync')}
        </label>
        {sessionSyncEnabled && (
          <label className="field">
            <span>
              {t('Remote sync directory')} <small>{t('Optional absolute path on shared storage.')}</small>
            </span>
            <input
              value={sessionSyncDir}
              placeholder="$HOME/.remote-codex/synced-sessions"
              onChange={(event) => setSessionSyncDir(event.target.value)}
            />
          </label>
        )}
        {server &&
          sessionSyncEnabled &&
          (savedSyncEnabled && savedSyncDir === (sessionSyncDir.trim() || 'auto') ? (
            <SessionSyncSection server={server.name} />
          ) : (
            <p className="muted">{t('Save settings to use this session sync directory.')}</p>
          ))}
        <label className="check-field">
          <input type="checkbox" checked={useProxy} onChange={(event) => setUseProxy(event.target.checked)} />
          {t('Use a proxy for remote commands')}
        </label>
        {useProxy && (
          <label className="field">
            <span>{t('Remote proxy URL')}</span>
            <input
              type="url"
              required
              value={proxy}
              placeholder="http://127.0.0.1:7890"
              onChange={(event) => setProxy(event.target.value)}
            />
          </label>
        )}
        {server && (
          <label className="check-field">
            <input type="checkbox" checked={background} onChange={(event) => setBackground(event.target.checked)} />
            {t('Keep submitted commands running after disconnect')}
          </label>
        )}
        <label className="field">
          <span>
            {t('Retry attempts')} <small>{t('Retry every 5 seconds. Changes apply to the next recovery.')}</small>
          </span>
          <input
            type="number"
            min={1}
            max={65535}
            step={1}
            required
            value={retryAttempts}
            onChange={(event) => setRetryAttempts(event.target.value)}
          />
        </label>
        {server && (
          <div className="field">
            <p className="muted">
              {t('If you expected this server to change, verify it over SSH and rebind its saved sessions.')}
            </p>
            <button type="button" disabled={busy} onClick={() => void trustIdentity()}>
              {pending === 'trust' ? t('Verifying remote identity…') : t('Trust remote identity')}
            </button>
            {reboundSessions !== null && (
              <p role="status">
                {t(
                  reboundSessions === 1
                    ? 'Trusted remote identity (rebound {count} session)'
                    : 'Trusted remote identity (rebound {count} sessions)',
                  { count: reboundSessions },
                )}
              </p>
            )}
          </div>
        )}
        <ErrorText message={error} />
        <div className="actions">
          <button type="button" disabled={busy} onClick={onClose}>
            {t('Cancel')}
          </button>
          <button className="primary" disabled={busy || Boolean(server && !config)}>
            {pending === 'save'
              ? server
                ? t('Saving…')
                : t('Connecting…')
              : server
                ? t('Save settings')
                : t('Add server')}
          </button>
        </div>
      </form>
    </Modal>
  );
}
