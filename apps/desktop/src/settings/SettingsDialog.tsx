import { useLocalizedDialog, ErrorText } from '../i18n/controls';
import { useI18n } from '../i18n';
import { useState } from 'react';
import type { CurrentWorkspace } from '../bridge/files';
import type { Catalog, Preferences } from '../bridge/types';
import { SelectField } from '../ui/SelectField';

import { call, failure, operationId } from '../bridge/client';
import { Modal } from '../ui/controls';
import { ArchivedSessions } from './ArchivedSessions';
import { CodexSettings } from './CodexSettings';
import { GeneralSettings } from './GeneralSettings';
import { ExtensionsSettings } from './ExtensionsSettings';
import { UpdatesSettings } from './UpdatesSettings';
import { McpSettings } from './McpSettings';
import { AccountUsagePanel } from '../usage/AccountUsagePanel';

const tabs = ['General', 'Codex', 'Extensions', 'MCP', 'Usage', 'Sessions', 'Updates'] as const;

export function SettingsDialog({
  preferences,
  onPreferences,
  onClose,
  catalog,
  server,
  workspace,
  session,
  initialTab = 'General',
}: {
  preferences: Preferences;
  onPreferences: (value: Partial<Preferences>) => void;
  onClose: () => void;
  catalog: Catalog;
  server: string | null;
  workspace: CurrentWorkspace | null;
  session: string | null;
  initialTab?: 'General' | 'MCP' | 'Usage' | 'Updates';
}) {
  const { t } = useI18n();
  const [tab, setTab] = useState<(typeof tabs)[number]>(initialTab);
  const [bound, setBound] = useState(workspace);
  const [dirty, setDirty] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const dialog = useLocalizedDialog();
  const leave = async () =>
    !dirty ||
    Boolean(
      await dialog.ask({
        title: 'Discard extension changes?',
        message: 'Save your configuration before leaving, or discard these changes.',
        choices: ['Discard changes'],
      }),
    );
  const close = () => {
    void leave().then((ok) => {
      if (ok) onClose();
    });
  };
  return (
    <>
      <Modal
        closeLabel={t('Close')}
        title={t('Settings')}
        className="settings-modal"
        onClose={close}
        closeDisabled={busy}
        wide
      >
        <div className="settings-layout">
          <nav className="settings-nav" aria-label={t('Settings sections')}>
            {tabs.map((name) => (
              <button
                key={name === 'Codex' || name === 'MCP' ? name : t(name)}
                className={tab === name ? 'selected' : ''}
                aria-current={tab === name ? 'page' : undefined}
                disabled={busy}
                onClick={() => {
                  if (tab !== name)
                    void leave().then((ok) => {
                      if (ok) {
                        setDirty(false);
                        setTab(name);
                      }
                    });
                }}
              >
                {name === 'Codex' || name === 'MCP' ? name : t(name)}
              </button>
            ))}
          </nav>
          <div className="settings-content">
            {tab === 'General' && <GeneralSettings report={(error) => setError(failure(error).message)} />}
            {tab === 'Updates' && <UpdatesSettings ask={dialog.ask} onBusy={setBusy} />}
            {tab === 'Codex' && <CodexSettings preferences={preferences} onPreferences={onPreferences} />}
            {tab === 'Extensions' && (
              <ExtensionsSettings
                key={workspace?.id ?? server ?? 'global'}
                server={server}
                workspace={workspace?.id ?? null}
                onDirty={setDirty}
                onBusy={setBusy}
              />
            )}
            {tab === 'Sessions' && <ArchivedSessions />}
            {tab === 'MCP' && (
              <>
                <label className="field">
                  <span>{t('Workspace')}</span>
                  <SelectField
                    label={t('MCP workspace')}
                    placeholder={t('Choose a workspace')}
                    options={catalog.workspaces.map((w) => ({
                      value: JSON.stringify([w.server, w.path]),
                      label: `${w.server} · ${w.path}`,
                    }))}
                    disabled={busy}
                    value={bound ? JSON.stringify([bound.server, bound.path]) : ''}
                    onValueChange={(value) => {
                      void (async () => {
                        if (!value || !(await leave())) return;
                        setBusy(true);
                        setError('');
                        try {
                          const [server, path] = JSON.parse(value);
                          const next = await call('workspace_open', {
                            operationId: operationId(),
                            server,
                            path,
                          });
                          setDirty(false);
                          setBound(next);
                        } catch (e) {
                          setError(failure(e).message);
                        } finally {
                          setBusy(false);
                        }
                      })();
                    }}
                  />
                </label>
                {bound ? (
                  <McpSettings
                    key={bound.id}
                    workspace={bound.id}
                    session={bound.id === workspace?.id ? session : null}
                    onDirty={setDirty}
                    onBusy={setBusy}
                  />
                ) : (
                  <p className="muted">{t('Choose a workspace to manage its remote MCP servers.')}</p>
                )}
              </>
            )}
            {tab === 'Usage' && <AccountUsagePanel />}
            <ErrorText message={error} />
          </div>
        </div>
      </Modal>
      {dialog.dialog}
    </>
  );
}
