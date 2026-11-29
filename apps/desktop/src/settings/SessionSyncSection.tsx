import { ErrorText } from '../i18n/controls';
import { useI18n } from '../i18n';
import { useState } from 'react';
import { call, failure, operationId } from '../bridge/client';
import type { SessionSyncEntry } from '../bridge/types';
import { Disclosure } from '../ui/Disclosure';

const stateLabels = {
  local_only: 'Local changes',
  synced: 'Synced',
  remote_newer: 'Remote changes',
  not_imported: 'Available to import',
} as const;

export function SessionSyncSection({ server }: { server: string }) {
  const { t } = useI18n();
  const [entries, setEntries] = useState<SessionSyncEntry[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [message, setMessage] = useState<'Session pushed.' | 'Session imported on this machine.' | ''>('');

  const run = async (action?: 'push' | 'pull', entry?: SessionSyncEntry) => {
    setBusy(true);
    setError('');
    setMessage('');
    try {
      if (action && entry) {
        await call(action === 'push' ? 'session_sync_push' : 'session_sync_pull', {
          operationId: operationId(),
          server,
          sessionId: entry.session_id,
        });
        setMessage(action === 'push' ? 'Session pushed.' : 'Session imported on this machine.');
      }
      setEntries(await call('session_sync_list', { operationId: operationId(), server, workspace: null }));
    } catch (error) {
      setError(failure(error).message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Disclosure title={t('Session sync')}>
      <button type="button" disabled={busy} onClick={() => void run()}>
        {busy ? t('Working…') : entries === null ? t('Load sessions') : t('Refresh sessions')}
      </button>
      {entries?.length === 0 && <p className="muted">{t('No local rollouts or synced sessions for this server.')}</p>}
      {entries?.map((entry) => (
        <div className="field" key={entry.session_id}>
          <strong>{entry.local?.title || entry.manifest?.title || entry.session_id}</strong>
          <small>
            {entry.local?.cwd ?? entry.manifest?.cwd} · {t(stateLabels[entry.state])}
          </small>
          <div className="actions start">
            {entry.local && (entry.state === 'local_only' || entry.state === 'synced') && (
              <button type="button" disabled={busy} onClick={() => void run('push', entry)}>
                {t('Push local session')}
              </button>
            )}
            {entry.manifest && (entry.state === 'not_imported' || entry.state === 'remote_newer') && (
              <button type="button" disabled={busy} onClick={() => void run('pull', entry)}>
                {entry.local ? t('Replace local copy') : t('Import to this machine')}
              </button>
            )}
          </div>
        </div>
      ))}
      {message && <p role="status">{t(message)}</p>}
      <ErrorText message={error} />
    </Disclosure>
  );
}
