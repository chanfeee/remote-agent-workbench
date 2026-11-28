import { useEffect, useState } from 'react';
import { call, failure, operationId } from '../bridge/client';
import type { ServerAuthentication as Access, AuthenticationChange } from '../bridge/commands';
import { ErrorText } from '../ui/controls';
import { Disclosure } from '../ui/Disclosure';
export function ServerAuthentication({ name }: { name: string }) {
  const [access, setAccess] = useState<Access | null>(null);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const change = async (change: AuthenticationChange | null) => {
    setBusy(true);
    setError('');
    try {
      const result = await call('server_authentication', { operationId: operationId(), name, change });
      setAccess(result);
    } catch (error) {
      setError(failure(error).message);
    } finally {
      setBusy(false);
    }
  };
  useEffect(() => {
    void change(null);
  }, [name]);
  if (!access?.password_saved) return null;
  return (
    <Disclosure title="SSH authentication">
      <div className="actions start">
        <button type="button" disabled={busy} onClick={() => void change({ action: 'forget_password' })}>
          Forget saved password
        </button>
      </div>
      <ErrorText message={error} />
    </Disclosure>
  );
}
