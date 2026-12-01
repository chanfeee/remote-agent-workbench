import { useState, type FormEvent } from 'react';
import { call, failure } from '../../bridge/client';
import { useI18n } from '../../i18n';
import { ErrorText, Modal } from '../../ui/controls';

export function FeedbackDialog({ sessionId, onClose }: { sessionId?: string | null; onClose: () => void }) {
  const { t } = useI18n();
  const [reason, setReason] = useState('');
  const [includeLogs, setIncludeLogs] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState('');
  async function send(event: FormEvent) {
    event.preventDefault();
    if (pending || !reason.trim()) return;
    setPending(true);
    setError('');
    try {
      await call('composer_feedback', {
        reason: reason.trim(),
        includeLogs,
        sessionId: includeLogs ? (sessionId ?? null) : null,
      });
      onClose();
    } catch (cause) {
      setError(failure(cause).message);
    } finally {
      setPending(false);
    }
  }
  return (
    <Modal
      title={t('Send Codex feedback')}
      description={t('Your feedback goes to OpenAI.')}
      onClose={onClose}
      closeLabel={t('Close')}
      closeDisabled={pending}
    >
      <form onSubmit={(event) => void send(event)}>
        <label className="field">
          <span>{t('Describe your feedback')}</span>
          <textarea
            autoFocus
            maxLength={4000}
            rows={5}
            value={reason}
            onChange={(event) => setReason(event.target.value)}
            disabled={pending}
          />
        </label>
        <label>
          <input
            type="checkbox"
            checked={includeLogs}
            onChange={(event) => setIncludeLogs(event.target.checked)}
            disabled={pending}
          />{' '}
          {t('Include diagnostic logs and available chat diagnostics')}
        </label>
        <ErrorText message={error} />
        <div className="actions">
          <button type="button" disabled={pending} onClick={onClose}>
            {t('Cancel')}
          </button>
          <button className="primary" type="submit" disabled={pending || !reason.trim()}>
            {t('Send feedback')}
          </button>
        </div>
      </form>
    </Modal>
  );
}
