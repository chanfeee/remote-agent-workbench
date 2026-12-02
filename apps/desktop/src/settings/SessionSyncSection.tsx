import { ErrorText } from '../i18n/controls';
import { translate, useI18n, type Message } from '../i18n';
import { useState } from 'react';
import { call, failure, operationId } from '../bridge/client';
import type { SessionSyncEntry, SessionSyncPullConflict } from '../bridge/types';
import { Disclosure } from '../ui/Disclosure';
import { useDialog } from '../ui/useDialog';

const stateLabels = {
  local_only: 'Local changes',
  synced: 'Synced',
  remote_newer: 'Remote changes',
  not_imported: 'Available to import',
  diverged: 'Local and remote changes',
} as const;

type MessageVars = Readonly<Record<string, string | number>>;

export function SessionSyncSection({ server }: { server: string }) {
  const { locale, t } = useI18n();
  const dialog = useDialog({ translate: (text) => translate(locale, text) });
  const [entries, setEntries] = useState<SessionSyncEntry[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [message, setMessage] = useState<Message | null>(null);
  const [messageVars, setMessageVars] = useState<MessageVars>();

  const list = () => call('session_sync_list', { operationId: operationId(), server, workspace: null });
  const status = (key: Message, vars?: MessageVars) => {
    setMessage(key);
    setMessageVars(vars);
  };

  const run = async (
    action?: 'push' | 'pull',
    entry?: SessionSyncEntry,
    pull?: { conflict: SessionSyncPullConflict; expectedRevision: number },
  ) => {
    setBusy(true);
    setError('');
    setMessage(null);
    setMessageVars(undefined);
    try {
      if (action && entry) {
        const args = { operationId: operationId(), server, sessionId: entry.session_id };
        if (action === 'push') {
          await call('session_sync_push', args);
          status('Session pushed.');
        } else {
          await call('session_sync_pull', { ...args, ...pull });
          status('Session imported on this machine.');
        }
      }
      setEntries(await list());
    } catch (error) {
      setError(failure(error).message);
    } finally {
      setBusy(false);
    }
  };

  const syncAllSafe = async () => {
    if (!entries) return;
    setBusy(true);
    setError('');
    setMessage(null);
    setMessageVars(undefined);
    let synced = 0;
    let failed = 0;
    let firstFailure = '';
    const conflicts = entries.filter((entry) => entry.state === 'diverged').length;
    try {
      for (const entry of entries) {
        const args = { operationId: operationId(), server, sessionId: entry.session_id };
        try {
          if (entry.state === 'local_only') {
            await call('session_sync_push', args);
            synced += 1;
          } else if (entry.state === 'not_imported' || entry.state === 'remote_newer') {
            await call('session_sync_pull', { ...args, conflict: 'reject' });
            synced += 1;
          }
        } catch (error) {
          failed += 1;
          firstFailure ||= failure(error).message;
        }
      }
      status('Synced {synced} sessions; skipped {conflicts} conflicts; failed {failed}.', {
        synced,
        conflicts,
        failed,
      });
      if (firstFailure) setError(firstFailure);
      setEntries(await list());
    } catch (error) {
      setError(failure(error).message);
    } finally {
      setBusy(false);
    }
  };

  const replaceDiverged = async (entry: SessionSyncEntry) => {
    const manifest = entry.manifest;
    if (!manifest) return;
    const device = manifest.source_installation.slice(0, 8);
    const syncedAt = new Date(manifest.synced_at * 1000).toLocaleString(locale);
    const answer = await dialog.ask({
      title: 'Replace divergent local session?',
      message: () =>
        t('Replace local session with revision {revision} from device {device}, synced at {syncedAt}?', {
          revision: manifest.revision,
          device,
          syncedAt,
        }),
      choices: ['Replace local copy'],
      cancelLabel: 'Cancel',
    });
    if (answer === 'Replace local copy') {
      void run('pull', entry, { conflict: 'replace', expectedRevision: manifest.revision });
    }
  };

  return (
    <Disclosure title={t('Session sync')}>
      <button type="button" disabled={busy} onClick={() => void run()}>
        {busy ? t('Working…') : entries === null ? t('Load sessions') : t('Refresh sessions')}
      </button>
      {entries !== null && entries.length > 0 && (
        <button type="button" disabled={busy} onClick={() => void syncAllSafe()}>
          {t('Sync all safe')}
        </button>
      )}
      {entries?.length === 0 && <p className="muted">{t('No local rollouts or synced sessions for this server.')}</p>}
      {entries?.map((entry) => (
        <div className="field" key={entry.session_id}>
          <strong>{entry.local?.title || entry.manifest?.title || entry.session_id}</strong>
          <small>
            {entry.local?.cwd ?? entry.manifest?.cwd} · {t(stateLabels[entry.state])}
          </small>
          {entry.manifest && (
            <small>
              {t('Remote revision {revision} · synced at {syncedAt} · source device {device}', {
                revision: entry.manifest.revision,
                syncedAt: new Date(entry.manifest.synced_at * 1000).toLocaleString(locale),
                device: entry.manifest.source_installation.slice(0, 8),
              })}
            </small>
          )}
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
            {entry.manifest && entry.state === 'diverged' && (
              <>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => {
                    if (entry.manifest) {
                      void run('pull', entry, {
                        conflict: 'keep_local_backup',
                        expectedRevision: entry.manifest.revision,
                      });
                    }
                  }}
                >
                  {t('Back up local & import')}
                </button>
                <button type="button" disabled={busy} onClick={() => void replaceDiverged(entry)}>
                  {t('Replace local copy')}
                </button>
              </>
            )}
          </div>
        </div>
      ))}
      {message && <p role="status">{t(message, messageVars)}</p>}
      <ErrorText message={error} />
      {dialog.dialog}
    </Disclosure>
  );
}
