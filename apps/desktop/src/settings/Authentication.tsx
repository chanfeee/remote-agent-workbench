import { useI18n } from '../i18n';
import { useState } from 'react';
import type { AuthPrompt } from '../bridge/types';
import { Modal } from '../ui/controls';

const titles = {
  host_key: 'Verify SSH host',
  password: 'SSH authentication',
  passphrase: 'Unlock SSH key',
  challenge: 'SSH verification',
} as const;

const labels = {
  password: 'Password',
  passphrase: 'Key passphrase',
  challenge: 'Response',
} as const;

export function Authentication({
  request,
  onAnswer,
}: {
  request: { id: string; prompt: AuthPrompt };
  onAnswer: (id: string, value: string | null) => void;
}) {
  const { t } = useI18n();
  const [value, setValue] = useState('');
  const { kind, message } = request.prompt;
  const host = kind === 'host_key';
  return (
    <Modal
      closeLabel={t('Close')}
      title={t(titles[kind])}
      description={
        host
          ? t('Compare this fingerprint with a trusted source before connecting.')
          : t('Authentication is required to connect to this server.')
      }
      onClose={() => onAnswer(request.id, null)}
    >
      <pre className="auth-prompt">{message}</pre>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          onAnswer(request.id, host ? 'yes' : value);
        }}
      >
        {!host && (
          <label className="field">
            <span>{t(labels[kind])}</span>
            <input
              autoFocus
              type="password"
              autoComplete="off"
              value={value}
              onChange={(event) => setValue(event.target.value)}
            />
          </label>
        )}
        <div className="actions">
          <button type="button" onClick={() => onAnswer(request.id, null)}>
            {t('Cancel')}
          </button>
          <button className="primary">{host ? t('Trust and connect') : t('Connect')}</button>
        </div>
      </form>
    </Modal>
  );
}
