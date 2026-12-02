import { useI18n, type Message } from '../i18n';
import { ChevronUp, X } from 'lucide-react';
import { Popover } from 'radix-ui';
import { useCallback, useState, useSyncExternalStore } from 'react';
import { call } from '../bridge/client';
import type { SessionAction } from '../bridge/session';
import type { Progress } from '../bridge/types';
import type { DraftStore } from '../chat/drafts/store';
import type { ChatSummary } from '../chat/store';
import type { Ask } from '../ui/useDialog';
import { IconButton } from '../ui/controls';
import { SessionConnectionControl } from './SessionConnectionControl';
import { contextStatus, errorStatus, operationStatus, type Status } from './status';
import styles from './StatusBar.module.css';

const draftProgress = {
  connecting: { label: 'Preparing session…', tone: 'busy' },
  settings: { label: 'Applying session settings…', tone: 'busy' },
  submitting: { label: 'Sending first message…', tone: 'busy' },
} as const;

function diagnosticLabel(detail: string, code?: string): Message | undefined {
  if (detail.startsWith('SSH/Kerberos authentication failed.')) return 'SSH/Kerberos authentication failed';
  if (
    code === 'SSH_AUTH_REQUIRED' ||
    code === 'SSH_SAVED_PASSWORD_REJECTED' ||
    detail.startsWith('SSH authentication is required') ||
    detail.startsWith('saved SSH password was rejected')
  )
    return 'SSH authentication failed';
  if (code === 'SERVICE_START_FAILED' || detail.startsWith('Remote service startup failed.'))
    return 'Remote service startup failed';
}

export function StatusBar({
  progress,
  transfers,
  jobs,
  drafts,
  draftKey,
  busy,
  openingPhase,
  openingError,
  ready,
  workspace,
  serverFiles,
  chat,
  appError,
  fileError,
  authenticating,
  ask,
  sessionAction,
  report,
}: {
  progress: Record<string, Progress>;
  transfers: React.ReactNode;
  jobs?: React.ReactNode;
  drafts: DraftStore;
  draftKey: string | null;
  busy: boolean;
  openingPhase?: 'opening' | 'history' | 'failed';
  openingError?: string | null;
  ready: boolean;
  workspace: boolean;
  serverFiles?: boolean;
  chat?: ChatSummary;
  appError: string;
  fileError: string;
  authenticating: boolean;
  ask?: Ask;
  sessionAction?: (id: string, action: Extract<SessionAction, { action: 'disconnect' | 'reconnect' }>) => Promise<void>;
  report: (error: unknown) => void;
}) {
  const { t } = useI18n();
  const draftStatus = useSyncExternalStore(
    useCallback((listener) => (draftKey ? drafts.subscribe(draftKey, listener) : () => {}), [drafts, draftKey]),
    useCallback(() => {
      const draft = draftKey ? drafts.get(draftKey) : null;
      return draft?.preparing ? draftProgress[draft.phase] : (draft?.error ?? null);
    }, [drafts, draftKey]),
  );
  // Updating an existing operation preserves its insertion order.
  const operations = Object.entries(progress).reverse();
  const current = operations[0];
  const transfer = current ? operationStatus(current[1]) : null;
  const status: Status = authenticating
    ? { label: t('Waiting for SSH authentication…'), tone: 'busy' }
    : transfer
      ? { label: transfer.label, tone: 'busy' }
      : openingPhase
        ? openingPhase === 'failed'
          ? errorStatus(openingError || 'Conversation could not be loaded')
          : {
              label: t(openingPhase === 'opening' ? 'Opening conversation…' : 'Loading conversation history…'),
              tone: 'busy',
            }
        : draftStatus
          ? typeof draftStatus === 'string'
            ? errorStatus(draftStatus)
            : { ...draftStatus, label: t(draftStatus.label) }
          : contextStatus({
              ready,
              busy,
              workspace,
              serverFiles,
              appError,
              fileError,
              closed: chat?.closed,
              environment: chat?.environment,
            });
  const environment = chat?.environment;
  const diagnostic =
    status.tone === 'attention' && status.detail
      ? diagnosticLabel(
          status.detail,
          !openingPhase && !draftStatus && environment?.status === 'action_required' ? environment.code : undefined,
        )
      : undefined;
  return (
    <footer className={styles.bar} aria-label={t('Workspace status')} data-session-id={chat?.session.id}>
      <div className={styles.summary} role="status" aria-live="polite" aria-atomic="true" data-state={status.tone}>
        <span
          aria-hidden="true"
          className={status.tone === 'busy' ? 'pulse' : `status-dot ${status.tone === 'online' ? 'online' : ''}`}
        />
        <span className={styles.label} title={status.detail ?? status.label}>
          {diagnostic ? t(diagnostic) : status.label}
        </span>
      </div>
      {transfer?.percent != null && !authenticating && (
        <progress aria-label={t('Transfer progress')} max={100} value={transfer.percent} />
      )}
      {current && <CancelOperation key={current[0]} id={current[0]} report={report} />}
      {operations.length > 1 && (
        <Popover.Root>
          <Popover.Trigger asChild>
            <button
              className={styles.operations}
              aria-label={t('Show {count} active operations', { count: operations.length })}
            >
              {t('{count} operations', { count: operations.length })} <ChevronUp size={12} />
            </button>
          </Popover.Trigger>
          <Popover.Portal>
            <Popover.Content
              className={styles.popover}
              side="top"
              align="end"
              sideOffset={8}
              collisionPadding={12}
              aria-label={t('Active operations')}
            >
              <h2>{t('Active operations')}</h2>
              <ul>
                {operations.map(([id, event]) => {
                  const item = operationStatus(event);
                  return (
                    <li key={id}>
                      <span className="pulse" aria-hidden="true" />
                      <span className={styles.label} title={item.label}>
                        {item.label}
                      </span>
                      {item.percent !== null && (
                        <progress aria-label={t('Transfer progress')} max={100} value={item.percent} />
                      )}
                      <CancelOperation id={id} report={report} />
                    </li>
                  );
                })}
              </ul>
            </Popover.Content>
          </Popover.Portal>
        </Popover.Root>
      )}
      <div className={styles.transfers}>{transfers}</div>
      {jobs}
      {chat && (
        <button
          className={styles.session}
          title={t('Copy session ID')}
          onClick={() => void navigator.clipboard.writeText(chat.session.id).catch(report)}
        >
          {chat.session.id.slice(0, 8)}
        </button>
      )}
      {ask && sessionAction && (
        <SessionConnectionControl chat={chat ?? null} ask={ask} sessionAction={sessionAction} report={report} />
      )}
    </footer>
  );
}

function CancelOperation({ id, report }: { id: string; report: (error: unknown) => void }) {
  const { t } = useI18n();
  const [cancelling, setCancelling] = useState(false);
  return (
    <IconButton
      className={styles.cancel}
      label={cancelling ? t('Cancelling operation…') : t('Cancel operation')}
      disabled={cancelling}
      onClick={() => {
        setCancelling(true);
        void call('cancel_operation', { id }).catch((error) => {
          setCancelling(false);
          report(error);
        });
      }}
    >
      <X size={12} />
    </IconButton>
  );
}
