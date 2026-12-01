import { useEffect, useState } from 'react';
import { call, failure } from '../../bridge/client';
import { useI18n } from '../../i18n';
import { ErrorText, Modal } from '../../ui/controls';

export function useMemoryCommand(sessionId: string | null | undefined, slash: boolean) {
  const [available, setAvailable] = useState<string | null>(null);
  useEffect(() => {
    if (!slash || !sessionId) return;
    let current = true;
    void call('session_memory', { id: sessionId, enabled: null }).then(
      (result) => {
        if (current) setAvailable(result ? sessionId : null);
      },
      () => {
        if (current) setAvailable(null);
      },
    );
    return () => {
      current = false;
    };
  }, [sessionId, slash]);
  return Boolean(sessionId && available === sessionId);
}

export function MemoryDialog({ sessionId, onClose }: { sessionId: string; onClose: () => void }) {
  const { t } = useI18n();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState('');
  async function update(enabled: boolean) {
    setPending(true);
    setError('');
    try {
      const available = await call('session_memory', { id: sessionId, enabled });
      if (available) onClose();
      else setError(t('Memories are unavailable for this chat.'));
    } catch (cause) {
      setError(failure(cause).message);
    } finally {
      setPending(false);
    }
  }
  return (
    <Modal
      title={t('Configure memories for this chat')}
      description={t('Choose whether this chat can use and generate memories.')}
      onClose={onClose}
      closeLabel={t('Close')}
      closeDisabled={pending}
    >
      <ErrorText message={error} />
      <div className="actions">
        <button disabled={pending} onClick={() => void update(false)}>
          {t('Disable memories')}
        </button>
        <button disabled={pending} onClick={() => void update(true)}>
          {t('Allow memories')}
        </button>
      </div>
    </Modal>
  );
}
