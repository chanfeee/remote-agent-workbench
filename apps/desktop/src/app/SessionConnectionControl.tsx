import { useRef, useState } from 'react';
import { useI18n } from '../i18n';
import type { SessionAction } from '../bridge/session';
import type { ChatSummary } from '../chat/store';
import type { Ask } from '../ui/useDialog';
import styles from './StatusBar.module.css';

type ConnectionAction = Extract<SessionAction, { action: 'disconnect' | 'reconnect' }>;

export function SessionConnectionControl({
  chat,
  ask,
  sessionAction,
  report,
}: {
  chat: ChatSummary | null;
  ask: Ask;
  sessionAction: (id: string, action: ConnectionAction) => Promise<void>;
  report: (error: unknown) => void;
}) {
  const { t } = useI18n();
  const pendingSessions = useRef(new Set<string>());
  const [pendingSessionIds, setPendingSessionIds] = useState<ReadonlySet<string>>(() => new Set());
  if (!chat) return null;
  const reconnect = chat.environment.status === 'disconnected';
  if (chat.closed || chat.environment.status === 'closed' || chat.environment.status === 'action_required') return null;

  const run = async () => {
    const id = chat.session.id;
    if (pendingSessions.current.has(id)) return;
    pendingSessions.current.add(id);
    setPendingSessionIds(new Set(pendingSessions.current));
    try {
      if (!reconnect && chat.turn) {
        const answer = await ask({
          title: 'Disconnect this session?',
          message:
            'Disconnect remote execution for this session? Running remote commands may be interrupted. This chat, history, and draft will stay open.',
          choices: ['Disconnect session'],
          cancelLabel: 'Cancel',
        });
        if (answer !== 'Disconnect session') return;
      }
      await sessionAction(id, { action: reconnect ? 'reconnect' : 'disconnect' });
    } catch (error) {
      report(error);
    } finally {
      pendingSessions.current.delete(id);
      setPendingSessionIds(new Set(pendingSessions.current));
    }
  };

  const label = reconnect ? 'Reconnect session' : 'Disconnect session';
  return (
    <button
      className={styles.sessionControl}
      aria-label={t(label)}
      disabled={pendingSessionIds.has(chat.session.id)}
      onClick={() => void run()}
    >
      {t(label)}
    </button>
  );
}
