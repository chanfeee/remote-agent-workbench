import { useEffect, useState } from 'react';
import { call, failure, operationId } from '../bridge/client';
import type { ConfigReport, Server } from '../bridge/types';
import { ErrorText, Modal } from '../ui/controls';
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
  const [server, setServer] = useState(initialServer);
  const savedAddress = server ? sshAddress(server) : '';
  const savedPort = server?.endpoint.port ?? 22;
  const [name, setName] = useState(server?.name ?? '');
  const [address, setAddress] = useState(savedAddress);
  const [port, setPort] = useState(String(savedPort));
  const [identity, setIdentity] = useState('');
  const [proxy, setProxy] = useState('');
  const [useProxy, setUseProxy] = useState(false);
  const [background, setBackground] = useState(true);
  const [retryAttempts, setRetryAttempts] = useState('10');
  const [sshKerberos, setSshKerberos] = useState<ServerSettings['sshKerberos']>('auto');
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
          setUseProxy(value('proxy.mode') === 'custom');
          setProxy(String(value('env.https_proxy') ?? ''));
          setBackground(value('background') !== false);
          setRetryAttempts(String(value('reconnect.max_attempts') ?? 10));
          const kerberos = value('ssh.kerberos');
          setSshKerberos(kerberos === 'authenticate' || kerberos === 'delegate' ? kerberos : 'auto');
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
        useProxy,
        proxy,
        background,
        retryAttempts,
        sshKerberos,
        executionMode,
        remoteCodexPath,
        syncSkills,
        serviceDataDir,
        sessionSyncEnabled,
        sessionSyncDir,
      },
      config,
    );
    try {
      if (server) {
        const nextName = name.trim();
        const nextAddress = address.trim();
        const nextPort = Number(port);
        let updated = server;
        if (nextName !== server.name || nextAddress !== savedAddress || nextPort !== savedPort) {
          updated = await call('server_update', {
            name: server.name,
            nextName,
            address: nextAddress,
            port: nextPort === savedPort ? server.endpoint.port : nextPort,
          });
          onServerChanged?.(server.name, updated.name);
          setServer(updated);
          setName(updated.name);
          setAddress(sshAddress(updated));
          setPort(String(updated.endpoint.port ?? 22));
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
            port: Number(port),
            identity: identity || null,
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
      title={server ? `Server settings · ${server.name}` : 'Add server'}
      description="Connect a remote execution environment over SSH."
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
          <span>Name</span>
          <input
            autoFocus
            required
            value={name}
            placeholder="development"
            onChange={(event) => setName(event.target.value)}
          />
        </label>
        <div className="form-grid">
          <label className="field">
            <span>SSH address</span>
            <input
              required
              value={address}
              placeholder="user@hostname"
              onChange={(event) => setAddress(event.target.value)}
            />
          </label>
          <label className="field port">
            <span>Port</span>
            <input
              type="number"
              min={1}
              max={65535}
              required
              value={port}
              onChange={(event) => setPort(event.target.value)}
            />
          </label>
        </div>
        {!server && (
          <label className="field">
            <span>
              SSH key <small>Optional · leave blank to use SSH agent or enter password when connecting</small>
            </span>
            <input
              value={identity}
              placeholder="/Users/you/.ssh/id_ed25519"
              onChange={(event) => setIdentity(event.target.value)}
            />
          </label>
        )}
        <label className="field">
          <span>
            <span id="server-ssh-kerberos-label">Kerberos (GSSAPI)</span>
            <small id="server-ssh-kerberos-note">
              Requires an active local Kerberos ticket (kinit). Forwarding is needed for AFS/cluster storage.
            </small>
          </span>
          <select
            aria-labelledby="server-ssh-kerberos-label"
            aria-describedby="server-ssh-kerberos-note"
            value={sshKerberos}
            onChange={(event) => setSshKerberos(event.target.value as ServerSettings['sshKerberos'])}
          >
            <option value="auto">Follow SSH config</option>
            <option value="authenticate">Authenticate with Kerberos ticket</option>
            <option value="delegate">Authenticate and forward ticket (ssh -K)</option>
          </select>
        </label>
        <label className="field">
          <span>Default execution mode</span>
          <select
            value={executionMode}
            onChange={(event) => setExecutionMode(event.target.value === 'unrestricted' ? 'unrestricted' : 'sandboxed')}
          >
            <option value="sandboxed">Sandboxed</option>
            <option value="unrestricted">Full Access</option>
          </select>
        </label>
        <label className="field">
          <span>
            Remote Codex executable <small>Absolute path on the server. Leave blank for automatic installation.</small>
          </span>
          <input
            value={remoteCodexPath}
            placeholder="/home/user/.local/bin/codex"
            onChange={(event) => setRemoteCodexPath(event.target.value)}
          />
        </label>
        <label className="field">
          <span>
            Remote service data directory{' '}
            <small>
              Optional private absolute path. Defaults to ~/.local/share/remote-codex. Shared cluster storage is
              supported.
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
          Sync local Codex Skills to this server
        </label>
        <label className="check-field">
          <input
            type="checkbox"
            checked={sessionSyncEnabled}
            onChange={(event) => setSessionSyncEnabled(event.target.checked)}
          />
          Enable cross-machine session sync
        </label>
        {sessionSyncEnabled && (
          <label className="field">
            <span>
              Remote sync directory <small>Optional absolute path on shared storage.</small>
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
            <p className="muted">Save settings to use this session sync directory.</p>
          ))}
        <label className="check-field">
          <input type="checkbox" checked={useProxy} onChange={(event) => setUseProxy(event.target.checked)} />
          Use a proxy for remote commands
        </label>
        {useProxy && (
          <label className="field">
            <span>Remote proxy URL</span>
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
            Keep submitted commands running after disconnect
          </label>
        )}
        <label className="field">
          <span>
            Retry attempts <small>Retry every 5 seconds. Changes apply to the next recovery.</small>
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
        {server && <ServerAuthentication key={`${savedAddress}:${server.endpoint.port}`} name={server.name} />}
        {server && (
          <div className="field">
            <p className="muted">
              If you expected this server to change, verify it over SSH and rebind its saved sessions.
            </p>
            <button type="button" disabled={busy} onClick={() => void trustIdentity()}>
              {pending === 'trust' ? 'Verifying remote identity…' : 'Trust remote identity'}
            </button>
            {reboundSessions !== null && (
              <p role="status">
                Trusted remote identity (rebound {reboundSessions} {reboundSessions === 1 ? 'session' : 'sessions'})
              </p>
            )}
          </div>
        )}
        <ErrorText message={error} />
        <div className="actions">
          <button type="button" disabled={busy} onClick={onClose}>
            Cancel
          </button>
          <button className="primary" disabled={busy || Boolean(server && !config)}>
            {pending === 'save' ? (server ? 'Saving…' : 'Connecting…') : server ? 'Save settings' : 'Add server'}
          </button>
        </div>
      </form>
    </Modal>
  );
}
