import { useEffect, useState } from 'react';
import { call, failure, operationId } from '../bridge/client';
import type { ConfigReport, Server } from '../bridge/types';
import { ErrorText, Modal } from '../ui/controls';
import { ServerAuthentication } from './ServerAuthentication';
import { SessionSyncSection } from './SessionSyncSection';
import { serverSettingsChanges, type ServerSettings } from './serverSettings';
export function ServerDialog({
  server,
  onClose,
  onSaved,
}: {
  server: Server | null;
  onClose: () => void;
  onSaved: () => void;
}) {
  const [name, setName] = useState(server?.name ?? '');
  const [address, setAddress] = useState(
    server ? `${server.endpoint.user ? `${server.endpoint.user}@` : ''}${server.endpoint.host}` : '',
  );
  const [port, setPort] = useState(String(server?.endpoint.port ?? 22));
  const [identity, setIdentity] = useState('');
  const [password, setPassword] = useState('');
  const [proxy, setProxy] = useState('');
  const [useProxy, setUseProxy] = useState(false);
  const [background, setBackground] = useState(true);
  const [retryAttempts, setRetryAttempts] = useState('10');
  const [executionMode, setExecutionMode] = useState<ServerSettings['executionMode']>('sandboxed');
  const [envPreset, setEnvPreset] = useState<ServerSettings['envPreset']>('none');
  const [envPassthrough, setEnvPassthrough] = useState('');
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
    if (server)
      void call('server_config', { name: server.name, updates: null, revision: null })
        .then((config) => {
          setConfig(config);
          const value = (key: string) => config.items.find((item) => item.key === key)?.value;
          setUseProxy(value('proxy.mode') === 'custom');
          setProxy(String(value('env.https_proxy') ?? ''));
          setBackground(value('background') !== false);
          setRetryAttempts(String(value('reconnect.max_attempts') ?? 10));
          setExecutionMode(value('execution.mode') === 'unrestricted' ? 'unrestricted' : 'sandboxed');
          setEnvPreset(value('execution.env_preset') === 'hpc' ? 'hpc' : 'none');
          setEnvPassthrough(String(value('execution.env_passthrough') ?? ''));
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
  }, [server]);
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
        executionMode,
        envPreset,
        envPassthrough,
        remoteCodexPath,
        syncSkills,
        serviceDataDir,
        sessionSyncEnabled,
        sessionSyncDir,
      },
      config,
    );
    try {
      if (server)
        await call('server_config', { name: server.name, updates: settings, revision: config?.saved_revision ?? null });
      else
        await call('server_save', {
          operationId: operationId(),
          input: {
            name,
            address,
            port: Number(port),
            identity: identity || null,
            password: password || null,
            settings,
          },
        });
      setPassword('');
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
      const result = await call('server_trust_identity', { name: server.name, operationId: operationId() });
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
            disabled={Boolean(server)}
            placeholder="development"
            onChange={(event) => setName(event.target.value)}
          />
        </label>
        <div className="form-grid">
          <label className="field">
            <span>SSH address</span>
            <input
              required
              disabled={Boolean(server)}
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
              disabled={Boolean(server)}
              value={port}
              onChange={(event) => setPort(event.target.value)}
            />
          </label>
        </div>
        {!server && (
          <>
            <label className="field">
              <span>
                SSH key <small>Optional · otherwise use SSH agent or password</small>
              </span>
              <input
                value={identity}
                placeholder="/Users/you/.ssh/id_ed25519"
                onChange={(event) => setIdentity(event.target.value)}
              />
            </label>
            <label className="field">
              <span>
                Password <small>Optional · saved securely in Keychain</small>
              </span>
              <input
                type="password"
                autoComplete="new-password"
                value={password}
                onChange={(event) => setPassword(event.target.value)}
              />
            </label>
          </>
        )}
        <label className="field">
          <span>Default execution mode</span>
          <select
            value={executionMode}
            aria-describedby="execution-mode-hint"
            onChange={(event) => setExecutionMode(event.target.value === 'unrestricted' ? 'unrestricted' : 'sandboxed')}
          >
            <option value="sandboxed">Sandboxed</option>
            <option value="unrestricted">Full Access</option>
          </select>
          <small id="execution-mode-hint">
            Linux workspace sandboxing uses <code>bwrap --unshare-user</code>, which can map supplementary groups to
            65534 (nobody) and break HTCondor’s <code>hep_q -g</code> or Kerberos/EOS group access. Choose Full Access
            on trusted HPC clusters.
          </small>
        </label>
        <label className="field">
          <span>Remote environment preset</span>
          <select value={envPreset} onChange={(event) => setEnvPreset(event.target.value === 'hpc' ? 'hpc' : 'none')}>
            <option value="none">None</option>
            <option value="hpc">HPC / CERN cluster</option>
          </select>
        </label>
        <label className="field">
          <span>
            Environment passthrough{' '}
            <small>
              Comma-separated remote variable names or <code>PREFIX_*</code> patterns.
            </small>
          </span>
          <input
            value={envPassthrough}
            placeholder="SITE_CONFIG, EXPERIMENT_*"
            onChange={(event) => setEnvPassthrough(event.target.value)}
          />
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
        {server && <ServerAuthentication name={server.name} />}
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
