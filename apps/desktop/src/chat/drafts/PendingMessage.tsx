import { translate, useI18n } from '../../i18n';
import { useState } from 'react';
import { Modal } from '../../ui/controls';
import { retainReferences } from '../composer/useFileCompletion';
import { ReplySkeleton } from '../ReplySkeleton';
import { clockTime, fullTime } from '../time';
import type { Draft, DraftStore } from './store';
import type { DraftSubmission } from './submit';
export function PendingMessage({
  draft,
  store,
  draftKey,
  submit,
}: {
  draft: Draft;
  store: DraftStore;
  draftKey: string;
  submit: (key: string, action: DraftSubmission) => Promise<void>;
}) {
  const { locale, t } = useI18n();
  const [edit, setEdit] = useState<string | null>(null);
  const pending = draft.pending;
  if (!pending) return null;
  return (
    <>
      <article className="message user" data-pending-submission="">
        <div className="message-body pending-message">{pending.text}</div>
        <time
          className="message-time"
          title={fullTime(pending.sentAt)}
          dateTime={new Date(pending.sentAt * 1000).toISOString()}
        >
          {clockTime(pending.sentAt)}
        </time>
      </article>
      {draft.preparing ? (
        <div aria-busy="true" aria-label={t('Preparing first message')}>
          <span className="sr-only" role="status">
            {t('Preparing your session…')}
          </span>
          <ReplySkeleton />
        </div>
      ) : (
        draft.error && (
          <div className="submission-error" role="alert">
            <p>{translate(locale, draft.error)}</p>
            <div className="actions start">
              <button onClick={() => void submit(draftKey, pending.action).catch(() => {})}>{t('Retry')}</button>
              <button onClick={() => setEdit(pending.text)}>{t('Edit')}</button>
              <button onClick={() => store.update(draftKey, (value) => ({ ...value, pending: null, error: null }))}>
                {t('Discard')}
              </button>
            </div>
          </div>
        )
      )}
      {edit !== null && (
        <Modal
          closeLabel={t('Close')}
          title={t('Edit unsent message')}
          description={t('Your next draft stays in the composer.')}
          onClose={() => setEdit(null)}
        >
          <label className="field">
            <span>{t('Message')}</span>
            <textarea
              autoFocus
              aria-label={t('Unsent message')}
              rows={6}
              value={edit}
              onChange={(event) => setEdit(event.target.value)}
            />
          </label>
          <div className="actions">
            <button onClick={() => setEdit(null)}>{t('Cancel')}</button>
            <button
              className="primary"
              disabled={!edit.trim()}
              onClick={() => {
                const text = edit.trim();
                store.update(draftKey, (value) => {
                  if (!value.pending || value.preparing) return value;
                  const previous = value.pending;
                  let action: DraftSubmission;
                  if (previous.action.action === 'submit') {
                    const references = retainReferences(previous.action.references ?? [], text);
                    const updated = { ...previous.action, text };
                    if (references.length) updated.references = references;
                    else delete updated.references;
                    action = updated;
                  } else {
                    action = {
                      action: 'goal',
                      goal: {
                        action: 'set',
                        objective: text,
                        token_budget: previous.action.goal.action === 'set' ? previous.action.goal.token_budget : null,
                      },
                    };
                  }
                  return { ...value, pending: { ...previous, text, action } };
                });
                setEdit(null);
              }}
            >
              {t('Save message')}
            </button>
          </div>
        </Modal>
      )}
    </>
  );
}
