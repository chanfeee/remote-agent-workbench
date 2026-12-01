import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { ReactNode } from 'react';
import { call, failure } from '../../bridge/client';
import type { GuardianDeniedAction } from '../../bridge/denials';
import type { SlashCommand, SlashCommandHandler } from '../commands';
import { useI18n } from '../../i18n';
import { ErrorText, Modal } from '../../ui/controls';
import styles from './approval-command.module.css';

export function useApprovalCommand(sessionId: string | null): {
  commands: SlashCommand[];
  run: SlashCommandHandler;
  dialog: ReactNode;
} {
  const { t } = useI18n();
  const [items, setItems] = useState<GuardianDeniedAction[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [open, setOpen] = useState(false);
  const [loading, setLoading] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const generation = useRef(0);
  const sessionRef = useRef(sessionId);
  sessionRef.current = sessionId;

  useEffect(() => {
    generation.current++;
    setItems([]);
    setSelectedId(null);
    setOpen(false);
    setLoading(false);
    setSubmitting(false);
    setError('');
    setNotice('');
  }, [sessionId]);

  const commands = useMemo<SlashCommand[]>(
    () => (sessionId ? [{ name: 'approve', description: t('Review a recent automatic approval denial') }] : []),
    [sessionId, t],
  );

  const run = useCallback<SlashCommandHandler>(
    async (name) => {
      if (name !== 'approve' || !sessionId) return;
      const current = ++generation.current;
      const expectedSession = sessionId;
      setOpen(true);
      setItems([]);
      setSelectedId(null);
      setError('');
      setNotice('');
      setLoading(true);
      try {
        const result = await call('session_denials', { id: expectedSession });
        if (generation.current !== current || sessionRef.current !== expectedSession) return;
        const recent = [...result].sort((left, right) => right.received_at_ms - left.received_at_ms);
        setItems(recent);
        setSelectedId(recent[0]?.review_id ?? null);
      } catch (cause) {
        if (generation.current === current && sessionRef.current === expectedSession) {
          setError(failure(cause).message);
        }
      } finally {
        if (generation.current === current && sessionRef.current === expectedSession) setLoading(false);
      }
    },
    [sessionId],
  );

  const selected = items.find((item) => item.review_id === selectedId);
  const confirm = async () => {
    if (!selected || !sessionId || submitting) return;
    const current = generation.current;
    const reviewId = selected.review_id;
    setSubmitting(true);
    setError('');
    try {
      await call('session_approve_denial', { id: sessionId, reviewId });
      if (generation.current !== current || sessionRef.current !== sessionId) return;
      setItems((previous) => previous.filter((item) => item.review_id !== reviewId));
      setOpen(false);
      setNotice(t('The approval request was sent to Codex. Check the conversation for its result.'));
    } catch (cause) {
      if (generation.current === current && sessionRef.current === sessionId) setError(failure(cause).message);
    } finally {
      if (generation.current === current && sessionRef.current === sessionId) setSubmitting(false);
    }
  };

  const close = () => {
    if (submitting) return;
    setOpen(false);
    setError('');
  };

  const dialog = (
    <>
      {notice && (
        <p className={styles.notice} role="status">
          {notice}
        </p>
      )}
      {open && (
        <Modal
          title={t('Review automatic approval denial')}
          description={t(
            'Review the exact action, rationale, and permissions below. Confirm once to ask Codex to approve this action.',
          )}
          onClose={close}
          closeDisabled={submitting}
          closeLabel={t('Close')}
          wide
          className={styles.modal}
        >
          {loading ? (
            <p role="status">{t('Loading denied actions…')}</p>
          ) : items.length === 0 ? (
            <p role="status">{t('No recent automatic review denials are available.')}</p>
          ) : (
            <div className={styles.content}>
              <fieldset className={styles.list} disabled={submitting}>
                <legend>{t('Recent denied actions')}</legend>
                {items.map((item) => (
                  <label key={item.review_id}>
                    <input
                      type="radio"
                      name="guardian-denial"
                      value={item.review_id}
                      checked={selectedId === item.review_id}
                      onChange={() => setSelectedId(item.review_id)}
                    />
                    <span>
                      <strong>{t('Action: {type}', { type: item.action_kind })}</strong>
                      <small>
                        {t('Rationale')}: {item.rationale}
                      </small>
                    </span>
                  </label>
                ))}
              </fieldset>
              {selected && (
                <section className={styles.detail} aria-label={t('Exact action details')}>
                  <dl>
                    <div>
                      <dt>{t('Risk level')}</dt>
                      <dd>{selected.risk_level}</dd>
                    </div>
                    <div>
                      <dt>{t('User authorization')}</dt>
                      <dd>{selected.user_authorization}</dd>
                    </div>
                    <div>
                      <dt>{t('Rationale')}</dt>
                      <dd>{selected.rationale}</dd>
                    </div>
                  </dl>
                  <strong>{t('Exact action')}</strong>
                  <pre>{selected.action_summary}</pre>
                </section>
              )}
            </div>
          )}
          <ErrorText message={error} />
          <div className="actions">
            <button type="button" disabled={submitting} onClick={close}>
              {t('Cancel')}
            </button>
            <button
              className="primary"
              type="button"
              disabled={loading || submitting || !selected}
              onClick={() => void confirm()}
            >
              {submitting ? t('Approving…') : t('Approve this exact action once')}
            </button>
          </div>
        </Modal>
      )}
    </>
  );

  return { commands, run, dialog };
}
