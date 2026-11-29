import { translate, useI18n } from '../i18n';
import { AlertCircle } from 'lucide-react';
import type { WorkspaceTarget } from '../bridge/files';
import styles from './ConversationLoading.module.css';
import { ReplySkeleton } from './ReplySkeleton';

export interface SessionOpening {
  id: string;
  target: WorkspaceTarget;
  title: string | null;
  phase: 'opening' | 'history' | 'failed';
  error: string | null;
  errorCode?: string | null;
}
export function ConversationLoading({
  opening,
  onRetry,
  onTrustAndRetry,
  onBack,
}: {
  opening: SessionOpening;
  onRetry: () => void;
  onTrustAndRetry: () => void;
  onBack: () => void;
}) {
  const { locale, t } = useI18n();
  const failed = opening.phase === 'failed';
  const identityChanged = opening.errorCode === 'REMOTE_IDENTITY_CHANGED';
  return (
    <section
      className={`chat ${styles.root}`}
      aria-label={t('Conversation')}
      aria-busy={!failed}
      data-loading-phase={opening.phase}
    >
      {failed ? (
        <div className={styles.failure} role="alert">
          <AlertCircle size={20} aria-hidden="true" />
          <h2>{t('Couldn’t open this conversation')}</h2>
          <p>{opening.error && translate(locale, opening.error)}</p>
          {identityChanged && (
            <p>
              {t('Trust the new identity only if you expected this server to change. This rebinds its saved sessions.')}
            </p>
          )}
          <div className="actions">
            <button onClick={onBack}>{t('Back')}</button>
            <button className="primary" onClick={identityChanged ? onTrustAndRetry : onRetry}>
              {identityChanged ? t('Trust new identity & retry') : t('Retry')}
            </button>
          </div>
        </div>
      ) : (
        <>
          <span className="sr-only" role="status">
            {t('Loading conversation…')}
          </span>
          <div className={styles.messages} aria-hidden="true">
            <div className={`${styles.block} ${styles.user}`} />
            <ReplySkeleton />
            <ReplySkeleton />
          </div>
          <div className={styles.composer} aria-hidden="true">
            <div className={`${styles.block} ${styles.input}`} />
            <div className={styles.controls}>
              <div className={styles.block} style={{ width: 58 }} />
              <div className={styles.block} style={{ width: 92 }} />
              <div className={`${styles.block} ${styles.send}`} />
            </div>
          </div>
        </>
      )}
    </section>
  );
}
