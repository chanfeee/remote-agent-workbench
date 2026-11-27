import { useState } from 'react';
import { call, failure, operationId } from '../bridge/client';
import type { SessionSyncEntry } from '../bridge/types';
import { ErrorText } from '../ui/controls';
import { Disclosure } from '../ui/Disclosure';

const stateLabels: Record<SessionSyncEntry['state'], string> = {
  local_only: 'Local changes',
  synced: 'Synced',
  remote_newer: 'Remote changes',
  not_imported: 'Available to import',
};

export function SessionSyncSection({ server }: { server: string }) {
  const [entries, setEntries] = useState<SessionSyncEntry[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [message, setMessage] = useState('');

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
    <Disclosure title="Session sync">
      <button type="button" disabled={busy} onClick={() => void run()}>
        {busy ? 'Working…' : entries === null ? 'Load sessions' : 'Refresh sessions'}
      </button>
      {entries?.length === 0 && <p className="muted">No local rollouts or synced sessions for this server.</p>}
      {entries?.map((entry) => (
        <div className="field" key={entry.session_id}>
          <strong>{entry.local?.title || entry.manifest?.title || entry.session_id}</strong>
          <small>
            {entry.local?.cwd ?? entry.manifest?.cwd} · {stateLabels[entry.state]}
          </small>
          <div className="actions start">
            {entry.local && (entry.state === 'local_only' || entry.state === 'synced') && (
              <button type="button" disabled={busy} onClick={() => void run('push', entry)}>
                Push local session
              </button>
            )}
            {entry.manifest && (entry.state === 'not_imported' || entry.state === 'remote_newer') && (
              <button type="button" disabled={busy} onClick={() => void run('pull', entry)}>
                {entry.local ? 'Replace local copy' : 'Import to this machine'}
              </button>
            )}
          </div>
        </div>
      ))}
      {message && <p role="status">{message}</p>}
      <ErrorText message={error} />
    </Disclosure>
  );
}
