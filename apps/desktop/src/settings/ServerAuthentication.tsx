import { ErrorText } from '../i18n/controls';
import { useI18n } from '../i18n';
import { useEffect, useState } from 'react';
import { call, failure, operationId } from '../bridge/client';
import type { ServerAuthentication as Access, AuthenticationChange } from '../bridge/commands';
import { Disclosure } from '../ui/Disclosure';
import type { ServerSettings } from './serverSettings';

export function ServerAuthentication({
  name,
  target,
  mode,
}: {
  name?: string;
  target: string;
  mode: ServerSettings['windowsSshTransport'] | 'unix';
}) {
  const { t } = useI18n();
  const [access, setAccess] = useState<Access | null>(null);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const change = async (change: AuthenticationChange | null) => {
    if (!name) return;
    setBusy(true);
    setError('');
    try {
      const result = await call('server_authentication', { operationId: operationId(), name, change });
      setAccess(result);
    } catch (error) {
      setError(failure(error).message);
    } finally {
      setBusy(false);
    }
  };
  useEffect(() => {
    void change(null);
  }, [name]);
  return (
    <>
      <div className="field">
        {target && <small>{t('SSH target · {target}', { target })}</small>}
        <small>
          {t(
            mode === 'native'
              ? 'Native Windows SSH uses local keys and IdentityFile. Choose Windows OpenSSH for SSH Agent, Kerberos, or advanced SSH configuration.'
              : 'SSH keys, IdentityFile, SSH Agent, and Kerberos (GSSAPI) follow your local OpenSSH configuration.',
          )}
        </small>
        {mode === 'unix' && <small>{t('Run kinit locally to obtain or renew a Kerberos ticket.')}</small>}
        {mode === 'openssh' && (
          <small>
            {t(
              'Windows OpenSSH uses batch mode. Verify the host key in your terminal and use your local SSH Agent or Windows Kerberos credentials.',
            )}
          </small>
        )}
      </div>
      {access?.password_saved && (
        <Disclosure title={t('SSH authentication')}>
          <div className="actions start">
            <button type="button" disabled={busy} onClick={() => void change({ action: 'forget_password' })}>
              {t('Forget saved password')}
            </button>
          </div>
        </Disclosure>
      )}
      <ErrorText message={error} />
    </>
  );
}
