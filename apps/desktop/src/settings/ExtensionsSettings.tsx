import { useEffect, useState } from 'react';
import { call, failure } from '../bridge/client';
import type { ExtensionSelection, LocalExtensions } from '../bridge/commands';
import { ErrorText } from '../ui/controls';

const sections = [
  { title: 'Local MCP servers', catalog: 'mcp', setting: 'disabled_mcp' },
  { title: 'Local Skills', catalog: 'skills', setting: 'disabled_skills' },
] as const;

export function ExtensionsSettings({
  onDirty,
  onBusy,
}: {
  onDirty: (value: boolean) => void;
  onBusy: (value: boolean) => void;
}) {
  const [catalog, setCatalog] = useState<LocalExtensions | null>(null);
  const [draft, setDraft] = useState<ExtensionSelection | null>(null);
  const [busy, setBusy] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const dirty = catalog !== null && JSON.stringify(draft) !== JSON.stringify(catalog.selection);
  useEffect(() => {
    let mounted = true;
    void call('local_extensions', {})
      .then((value) => {
        if (!mounted) return;
        setCatalog(value);
        setDraft(value.selection);
      })
      .catch((error) => {
        if (mounted) setError(failure(error).message);
      })
      .finally(() => {
        if (mounted) setLoading(false);
      });
    return () => {
      mounted = false;
    };
  }, []);
  useEffect(() => onDirty(dirty), [dirty, onDirty]);

  if (!catalog || !draft)
    return loading ? <p className="muted">Loading local extensions…</p> : <ErrorText message={error} />;

  const save = async () => {
    setBusy(true);
    onBusy(true);
    setError('');
    try {
      await call('save_local_extensions', { selection: draft });
      setCatalog({ ...catalog, selection: draft });
    } catch (error) {
      setError(failure(error).message);
    } finally {
      setBusy(false);
      onBusy(false);
    }
  };

  return (
    <>
      <p className="muted">Choose which local extensions this app uses. Reopen a session to apply changes.</p>
      <fieldset className="settings-fields" disabled={busy}>
        {sections.map(({ title, catalog: key, setting }) => (
          <section key={key}>
            <h3>{title}</h3>
            {catalog[key].length === 0 && <p className="muted">None found.</p>}
            {catalog[key].map(({ id, name, enabled_in_codex }) => (
              <label className="check-field" key={id} title={key === 'skills' ? id : undefined}>
                <input
                  type="checkbox"
                  checked={enabled_in_codex && !draft[setting].includes(id)}
                  disabled={!enabled_in_codex}
                  onChange={(event) => {
                    const list = event.target.checked
                      ? draft[setting].filter((item) => item !== id)
                      : [...draft[setting], id].sort();
                    setDraft({ ...draft, [setting]: list });
                  }}
                />
                <span>
                  {name}
                  {!enabled_in_codex && <small className="muted"> · Disabled in Codex</small>}
                </span>
              </label>
            ))}
          </section>
        ))}
      </fieldset>
      <ErrorText message={error} />
      <div className="actions">
        <button className="primary" disabled={busy || !dirty} onClick={() => void save()}>
          Save selection
        </button>
      </div>
    </>
  );
}
