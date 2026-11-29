import { ErrorText } from '../i18n/controls';
import { useI18n } from '../i18n';
import { useEffect, useState } from 'react';
import { call, failure, operationId } from '../bridge/client';
import type {
  ExtensionCatalog,
  ExtensionEntry,
  ExtensionRouteChange,
  ExtensionRules,
  ExtensionScope,
  ExtensionSelection,
  McpRoute,
  SkillRoute,
} from '../bridge/types';
import { SelectField } from '../ui/SelectField';

const scopeLabels = { global: 'Global', server: 'Current Server', workspace: 'Current Workspace' } as const;
const sourceLabels = { local: 'Local', remote_user: 'Remote user', remote_workspace: 'Remote workspace' } as const;
const routeLabels = { local: 'Local', remote: 'Remote', local_sync: 'Local sync', off: 'Off' } as const;
const mcpOptions: McpRoute[] = ['remote', 'local', 'off'];
const skillOptions: SkillRoute[] = ['remote', 'local_sync', 'off'];

export function ExtensionsSettings({
  server,
  workspace,
  onDirty,
  onBusy,
}: {
  server: string | null;
  workspace: string | null;
  onDirty: (value: boolean) => void;
  onBusy: (value: boolean) => void;
}) {
  const { t } = useI18n();
  const [catalog, setCatalog] = useState<ExtensionCatalog | null>(null);
  const [scope, setScope] = useState<ExtensionScope>(workspace ? 'workspace' : server ? 'server' : 'global');
  const [changes, setChanges] = useState<Partial<Record<ExtensionScope, ExtensionRouteChange[]>>>({});
  const [selection, setSelection] = useState<ExtensionSelection | null>(null);
  const [busy, setBusy] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const routingDirty = Object.values(changes).some((items) => items.length > 0);
  const localDirty = selection !== null && JSON.stringify(selection) !== JSON.stringify(catalog?.local.selection);

  useEffect(() => {
    let mounted = true;
    const id = operationId();
    void call('extension_catalog', { operationId: id, server, workspace })
      .then((value) => {
        if (!mounted) return;
        setCatalog(value);
        setSelection(value.local.selection);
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
  }, [server, workspace]);
  useEffect(() => onDirty(routingDirty || localDirty), [routingDirty, localDirty, onDirty]);

  if (!catalog || !selection)
    return loading ? <p className="muted">{t('Loading extensions…')}</p> : <ErrorText message={error} />;

  const scopes: ExtensionScope[] = [
    'global',
    ...(server ? ['server' as const] : []),
    ...(workspace ? ['workspace' as const] : []),
  ];
  const drafts = { ...catalog.rules };
  for (const level of scopes) {
    const mcp = new Map(Object.entries(catalog.rules[level].mcp));
    const skills = new Map(Object.entries(catalog.rules[level].skills));
    for (const change of changes[level] ?? []) {
      if (change.kind === 'mcp') {
        if (change.route === null) mcp.delete(change.name);
        else mcp.set(change.name, change.route);
      } else if (change.route === null) skills.delete(change.name);
      else skills.set(change.name, change.route);
    }
    drafts[level] = { mcp: Object.fromEntries(mcp), skills: Object.fromEntries(skills) };
  }

  const inherited: ExtensionRules =
    scope === 'workspace'
      ? {
          mcp: { ...drafts.global.mcp, ...drafts.server.mcp },
          skills: { ...drafts.global.skills, ...drafts.server.skills },
        }
      : scope === 'server'
        ? drafts.global
        : { mcp: {}, skills: {} };

  const edit = (change: ExtensionRouteChange) => {
    const saved =
      change.kind === 'mcp'
        ? lookup(catalog.rules[scope].mcp, change.name)
        : lookup(catalog.rules[scope].skills, change.name);
    setChanges((previous) => {
      const next = (previous[scope] ?? []).filter((item) => item.kind !== change.kind || item.name !== change.name);
      if (change.route !== saved) next.push(change);
      return { ...previous, [scope]: next };
    });
  };

  const save = async () => {
    setBusy(true);
    onBusy(true);
    setError('');
    try {
      for (const level of scopes) {
        const pending = changes[level];
        if (!pending?.length) continue;
        await call('save_extension_routes', {
          operationId: operationId(),
          scope: level,
          server,
          workspace,
          changes: pending,
        });
        setCatalog((current) => current && { ...current, rules: { ...current.rules, [level]: drafts[level] } });
        setChanges((previous) => ({ ...previous, [level]: [] }));
      }
      if (localDirty) {
        await call('save_local_extensions', { selection });
        setCatalog(
          (current) =>
            current && {
              ...current,
              local: { ...current.local, selection },
              skills: current.skills.map((skill) => {
                if (skill.source !== 'local') return skill;
                const native = current.local.skills.find((entry) => entry.id === skill.path);
                return {
                  ...skill,
                  enabled: native?.enabled_in_codex === true && !selection.disabled_skills.includes(native.id),
                };
              }),
            },
        );
      }
    } catch (error) {
      setError(failure(error).message);
    } finally {
      setBusy(false);
      onBusy(false);
    }
  };

  return (
    <>
      <label className="field">
        <span>{t('Routing scope')}</span>
        <SelectField
          label={t('Extension routing scope')}
          placeholder={t('Choose…')}
          value={scope}
          options={scopes.map((value) => ({ value, label: t(scopeLabels[value]) }))}
          disabled={busy}
          onValueChange={(value) => setScope(value as ExtensionScope)}
        />
      </label>
      <p className="muted">
        {t('Workspace rules override server and global rules. Reopen a session to apply changes.')}
      </p>
      {catalog.warnings.length === 1 && <p className="muted">{catalog.warnings[0]}</p>}
      {catalog.warnings.length > 1 && (
        <details className="settings-group">
          <summary>{t('Discovery warnings ({count})', { count: catalog.warnings.length })}</summary>
          <ul>
            {catalog.warnings.map((warning, index) => (
              <li key={index}>{warning}</li>
            ))}
          </ul>
        </details>
      )}
      <fieldset className="settings-fields" disabled={busy}>
        <RoutingSection
          title="Skills"
          entries={catalog.skills}
          rules={drafts[scope].skills}
          inherited={inherited.skills}
          options={skillOptions}
          busy={busy}
          edit={(name, route) => edit({ kind: 'skill', name, route })}
        />
        <RoutingSection
          title={t('MCP servers')}
          entries={catalog.mcp}
          rules={drafts[scope].mcp}
          inherited={inherited.mcp}
          options={mcpOptions}
          busy={busy}
          edit={(name, route) => edit({ kind: 'mcp', name, route })}
        />
        <details className="settings-group">
          <summary>{t('Local Codex preferences')}</summary>
          {(
            [
              { title: 'Local Skills', entries: catalog.local.skills, key: 'disabled_skills' },
              { title: 'Local MCP servers', entries: catalog.local.mcp, key: 'disabled_mcp' },
            ] as const
          ).map(({ title, entries, key }) => (
            <section key={key} className="settings-group">
              <h3>{t(title)}</h3>
              {entries.length === 0 && <p className="muted">{t('None found.')}</p>}
              {entries.map(({ id, name, enabled_in_codex }) => (
                <label className="check-field" key={id} title={id}>
                  <input
                    type="checkbox"
                    checked={enabled_in_codex && !selection[key].includes(id)}
                    disabled={!enabled_in_codex}
                    onChange={(event) => {
                      const list = event.target.checked
                        ? selection[key].filter((item) => item !== id)
                        : [...selection[key], id].sort();
                      setSelection({ ...selection, [key]: list });
                    }}
                  />
                  <span>
                    {name}
                    {!enabled_in_codex && <small className="muted"> {t('· Disabled in Codex')}</small>}
                  </span>
                </label>
              ))}
            </section>
          ))}
        </details>
      </fieldset>
      <ErrorText message={error} />
      <div className="actions">
        <button className="primary" disabled={busy || (!routingDirty && !localDirty)} onClick={() => void save()}>
          {busy ? t('Saving…') : t('Save extension settings')}
        </button>
      </div>
    </>
  );
}

function lookup<T>(rules: Record<string, T>, name: string): T | null {
  return Object.hasOwn(rules, name) ? rules[name] : null;
}

function RoutingSection<T extends McpRoute | SkillRoute>({
  title,
  entries,
  rules,
  inherited,
  options,
  busy,
  edit,
}: {
  title: string;
  entries: ExtensionEntry[];
  rules: Record<string, T>;
  inherited: Record<string, T>;
  options: T[];
  busy: boolean;
  edit: (name: string, route: T | null) => void;
}) {
  const { t } = useI18n();
  const grouped = new Map(Object.keys(rules).map((name) => [name, [] as ExtensionEntry[]]));
  for (const entry of entries) {
    const sources = grouped.get(entry.name) ?? [];
    sources.push(entry);
    grouped.set(entry.name, sources);
  }
  return (
    <section className="settings-group">
      <h3>{title}</h3>
      {grouped.size === 0 && <p className="muted">{t('None found.')}</p>}
      {[...grouped]
        .sort(([a], [b]) => a.localeCompare(b))
        .map(([name, sources]) => {
          const fallback = lookup(inherited, name);
          return (
            <div className="extension-route" key={name}>
              <div className="extension-sources">
                <strong>{name}</strong>
                <div>
                  {sources.map((entry) => (
                    <span
                      className="extension-source"
                      key={JSON.stringify([entry.source, entry.path])}
                      title={[entry.path, entry.description].filter(Boolean).join('\n')}
                    >
                      {t(sourceLabels[entry.source])}
                      {!entry.enabled && t(' · Disabled')}
                    </span>
                  ))}
                  {sources.length === 0 && <small className="muted">{t('Unavailable in this context')}</small>}
                </div>
              </div>
              <SelectField
                label={t('{title} routing for {name}', { title, name })}
                placeholder={t('Choose…')}
                value={lookup(rules, name) ?? 'inherit'}
                disabled={busy}
                options={[
                  {
                    value: 'inherit',
                    label: fallback ? t('Inherit ({route})', { route: t(routeLabels[fallback]) }) : t('Default'),
                  },
                  ...options.map((value) => ({ value, label: t(routeLabels[value]) })),
                ]}
                onValueChange={(value) => edit(name, value === 'inherit' ? null : (value as T))}
              />
            </div>
          );
        })}
    </section>
  );
}
