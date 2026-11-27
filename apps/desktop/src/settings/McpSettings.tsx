import { Plus, Trash2 } from 'lucide-react';
import { useEffect, useState } from 'react';
import { call, failure } from '../bridge/client';
import type { McpConfig, McpStatus } from '../bridge/types';
import { ErrorText, IconButton } from '../ui/controls';
export function McpSettings({
  workspace,
  session,
  onDirty,
  onBusy,
}: {
  workspace: string;
  session: string | null;
  onDirty: (dirty: boolean) => void;
  onBusy: (busy: boolean) => void;
}) {
  const [config, setConfig] = useState<McpConfig>({ servers: [], revision: null });
  const [saved, setSaved] = useState('[]');
  const [statuses, setStatuses] = useState<McpStatus[]>([]);
  const [selected, setSelected] = useState(0);
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState('');
  useEffect(() => {
    void call('project_mcp', { workspace, servers: null, revision: null })
      .then((value) => {
        setConfig(value);
        setSaved(JSON.stringify(value.servers));
      })
      .catch((error) => setError(failure(error).message))
      .finally(() => setBusy(false));
    if (session)
      void call('session_mcp', { id: session })
        .then(setStatuses)
        .catch((error) => setError(failure(error).message));
  }, [workspace, session]);
  useEffect(() => onDirty(JSON.stringify(config.servers) !== saved), [config.servers, saved, onDirty]);
  const server = config.servers[selected];
  const update = (key: 'name' | 'definition', value: string) =>
    setConfig((previous) => ({
      ...previous,
      servers: previous.servers.map((s, index) => (index === selected ? { ...s, [key]: value } : s)),
    }));
  const add = (definition: string) => {
    setSelected(config.servers.length);
    setConfig({ ...config, servers: [...config.servers, { name: '', definition }] });
  };
  return (
    <>
      <p className="muted">Remote workspace MCP servers. Reopen the session to review trust and apply changes.</p>
      <fieldset disabled={busy} className="settings-fields">
        <div className="mcp-manager">
          <div className="mcp-list">
            {config.servers.map((server, index) => (
              <button key={index} className={selected === index ? 'selected' : ''} onClick={() => setSelected(index)}>
                {server.name || 'Unnamed server'}
              </button>
            ))}
            <button onClick={() => add('command = ""\nargs = []\n')}>
              <Plus size={14} /> Add stdio
            </button>
            <button onClick={() => add('url = ""\n')}>
              <Plus size={14} /> Add HTTP/SSE
            </button>
          </div>
          <div className="mcp-definition">
            {server ? (
              <>
                <div className="form-grid">
                  <label className="field">
                    <span>Name</span>
                    <input value={server.name} onChange={(event) => update('name', event.target.value)} />
                  </label>
                  <IconButton
                    label="Remove MCP server"
                    onClick={() => {
                      setConfig({ ...config, servers: config.servers.filter((_, index) => index !== selected) });
                      setSelected(0);
                    }}
                  >
                    <Trash2 size={15} />
                  </IconButton>
                </div>
                <label className="field">
                  <span>Stdio or HTTP/SSE configuration · TOML</span>
                  <textarea
                    className="code-input"
                    rows={12}
                    spellCheck={false}
                    value={server.definition}
                    onChange={(event) => update('definition', event.target.value)}
                  />
                </label>
                {statuses.find((s) => s.name === server.name) && (
                  <small>{statuses.find((s) => s.name === server.name)?.status}</small>
                )}
              </>
            ) : (
              <p className="muted">No remote MCP servers configured.</p>
            )}
          </div>
        </div>
      </fieldset>
      <ErrorText message={error} />
      <div className="actions">
        <button
          className="primary"
          disabled={busy || JSON.stringify(config.servers) === saved}
          onClick={() => {
            setBusy(true);
            onBusy(true);
            setError('');
            void call('project_mcp', { workspace, servers: config.servers, revision: config.revision })
              .then((value) => {
                setConfig(value);
                setSaved(JSON.stringify(value.servers));
              })
              .catch((error) => setError(failure(error).message))
              .finally(() => {
                setBusy(false);
                onBusy(false);
              });
          }}
        >
          {busy ? 'Working…' : 'Save configuration'}
        </button>
      </div>
    </>
  );
}
