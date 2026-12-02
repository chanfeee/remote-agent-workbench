import { ErrorText } from '../i18n/controls';
import { useI18n } from '../i18n';
import { useState } from 'react';
import { isAbsoluteLocalPath } from '../bridge/platform';
import type { Preferences } from '../bridge/types';
import { Disclosure } from '../ui/Disclosure';
import { AccountUsagePanel } from '../usage/AccountUsagePanel';
import {
  cancelNativeLogin,
  refreshNativeStatus,
  selectNativeProgram,
  startNativeLogin,
  useNativeAccount,
} from '../usage/native';
export function CodexSettings({
  preferences,
  onPreferences,
}: {
  preferences: Preferences;
  onPreferences: (value: Partial<Preferences>) => void;
}) {
  const { t } = useI18n();
  const { status: native, login, loading, error, busy } = useNativeAccount();
  const [path, setPath] = useState(preferences.codex_program ?? '');
  return (
    <>
      <div className="settings-section">
        <h3>{t('Account')}</h3>
        {native && (
          <>
            <div className="account-status">
              <span className={`status-dot ${native.account.logged_in ? 'online' : ''}`} />
              <span>{native.account.logged_in ? (native.account.email ?? t('Signed in')) : t('Not signed in')}</span>
              <small>{native.account.plan}</small>
            </div>
          </>
        )}
        <div className="actions start">
          {native !== null && !native.account.logged_in && !login && (
            <button disabled={busy} onClick={() => void startNativeLogin()}>
              {t('Sign in with ChatGPT')}
            </button>
          )}
          <button aria-busy={loading} onClick={() => void refreshNativeStatus()}>
            {t('Refresh status')}
          </button>
        </div>
        {login && (
          <div className="login-wait">
            {t('Complete sign-in in your browser.')}
            <button disabled={busy} onClick={() => void cancelNativeLogin()}>
              {t('Cancel sign-in')}
            </button>
          </div>
        )}
      </div>
      <AccountUsagePanel />
      <section className="settings-group codex-installation">
        <h3>{t('Installation')}</h3>
        <div className="key-value">
          <span>{t('Local Codex')}</span>
          <span>{native?.version ?? t('Checking…')}</span>
        </div>
        {native && (
          <div className="program-path" title={native.program}>
            {native.program}
          </div>
        )}
        <p className="settings-caption">{t('Install and update with Codex’s native tools.')}</p>
        <Disclosure title={t('Codex executable')}>
          <label className="field">
            <span>{t('Absolute local path')}</span>
            <input
              value={path}
              onChange={(event) => setPath(event.target.value)}
              placeholder="/Users/you/.local/bin/codex"
            />
          </label>
          <button
            disabled={!isAbsoluteLocalPath(path) || busy || Boolean(login)}
            onClick={async () => {
              const status = await selectNativeProgram(path);
              if (status) onPreferences({ codex_program: status.program });
            }}
          >
            {t('Use this installation')}
          </button>
        </Disclosure>
      </section>
      <ErrorText message={error} />
    </>
  );
}
