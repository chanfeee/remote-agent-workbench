import { useEffect, useSyncExternalStore } from 'react';
import { call, failure, listen, openLink } from '../bridge/client';
import type { AccountUsage } from '../bridge/session';
import type { NativeStatus } from '../bridge/types';
import { invalidateSessionDefaults } from '../chat/drafts/defaults';
import { useVisibleRefresh } from './visible';

interface Snapshot {
  value: AccountUsage | null;
  updatedAt: number | null;
  error: string | null;
  loading: boolean;
}
let snapshot: Snapshot = { value: null, updatedAt: null, error: null, loading: false };
interface NativeAccount {
  status: NativeStatus | null;
  login: string | null;
  loading: boolean;
  busy: boolean;
  error: string | null;
}
let account: NativeAccount = { status: null, login: null, loading: false, busy: false, error: null };
let accountRequest = 0;
let loginPoll: ReturnType<typeof setInterval> | undefined;
let epoch = 0;
let attempted = 0;
let pending: Promise<void> | null = null;
const listeners = new Set<() => void>();
const emit = () => {
  for (const listener of listeners) listener();
};
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};
export function invalidateNativeUsage() {
  ++epoch;
  attempted = 0;
  pending = null;
  snapshot = { value: null, updatedAt: null, error: null, loading: false };
  emit();
}
function updateAccount(patch: Partial<NativeAccount>) {
  const previousLogin = account.login;
  account = { ...account, ...patch };
  if (previousLogin !== account.login) {
    clearInterval(loginPoll);
    loginPoll = account.login ? setInterval(refreshVisibleAccount, 2000) : undefined;
  }
  emit();
}

function acceptNativeStatus(status: NativeStatus, selected = false) {
  const previous = account.status;
  const changed = previous
    ? previous.program !== status.program || JSON.stringify(previous.account) !== JSON.stringify(status.account)
    : status.account.logged_in;
  updateAccount({ status, login: status.account.logged_in ? null : account.login, loading: false, error: null });
  const staleUsage = status.account.logged_in && snapshot.value?.availability === 'signed_out';
  if (changed || selected || staleUsage) {
    invalidateNativeUsage();
    void refreshNativeUsage(true);
  }
}

export async function refreshNativeStatus() {
  if (!accountRequest) {
    window.addEventListener('focus', refreshVisibleAccount);
    document.addEventListener('visibilitychange', refreshVisibleAccount);
  }
  const request = ++accountRequest;
  invalidateSessionDefaults();
  updateAccount({ loading: true });
  try {
    const status = await call('native_status');
    if (request === accountRequest) acceptNativeStatus(status);
  } catch (error) {
    if (request === accountRequest) updateAccount({ loading: false, error: failure(error).message });
  }
}

function refreshVisibleAccount() {
  if (!document.hidden && !account.loading && !account.status?.account.logged_in) void refreshNativeStatus();
}

export function useNativeAccount() {
  const state = useSyncExternalStore(subscribe, () => account);
  useEffect(() => {
    if (!account.loading) void refreshNativeStatus();
  }, []);
  return state;
}

listen((event) => {
  if (event.kind !== 'native_account_changed') return;
  if (accountRequest > 0) {
    void refreshNativeStatus();
  } else {
    invalidateSessionDefaults();
    invalidateNativeUsage();
  }
});

export async function startNativeLogin() {
  if (!account.status || account.status.account.logged_in || account.login || account.busy) return;
  updateAccount({ busy: true, error: null });
  try {
    const result = await call('native_login', { cancelId: null });
    if (!result) throw new Error('Codex did not start login.');
    if (!account.status.account.logged_in) {
      updateAccount({ login: result.id });
      await openLink(result.url);
    }
  } catch (error) {
    updateAccount({ error: failure(error).message });
  } finally {
    updateAccount({ busy: false });
  }
}

export async function cancelNativeLogin() {
  if (!account.login || account.busy) return;
  const cancelId = account.login;
  updateAccount({ busy: true, error: null });
  try {
    await call('native_login', { cancelId });
    updateAccount({ login: null });
  } catch (error) {
    updateAccount({ error: failure(error).message });
  } finally {
    updateAccount({ busy: false });
  }
}

export async function selectNativeProgram(path: string) {
  if (account.login || account.busy) return;
  updateAccount({ busy: true, error: null });
  try {
    const status = await call('native_select', { path });
    ++accountRequest;
    invalidateSessionDefaults();
    acceptNativeStatus(status, true);
    return status;
  } catch (error) {
    updateAccount({ error: failure(error).message });
  } finally {
    updateAccount({ busy: false });
  }
}
export function refreshNativeUsage(force = false): Promise<void> {
  if (pending) return pending;
  if (!force && Date.now() - attempted < 60000) return Promise.resolve();
  attempted = Date.now();
  const request = epoch;
  snapshot = { ...snapshot, loading: true };
  emit();
  pending = call('native_usage')
    .then((value) => {
      if (request === epoch) snapshot = { value, updatedAt: Date.now() / 1000, error: null, loading: false };
    })
    .catch((error) => {
      if (request === epoch) snapshot = { ...snapshot, error: failure(error).message, loading: false };
    })
    .finally(() => {
      if (request === epoch) {
        pending = null;
        emit();
      }
    });
  return pending;
}
export function useNativeUsage(active: boolean) {
  const state = useSyncExternalStore(subscribe, () => snapshot);
  useVisibleRefresh(() => {
    void refreshNativeUsage();
  }, active);
  return state;
}
