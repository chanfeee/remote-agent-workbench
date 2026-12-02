import { useI18n } from '../i18n';
import { ListTodo } from 'lucide-react';
import { Popover } from 'radix-ui';
import { useEffect, useState } from 'react';
import type { CachedSession } from '../bridge/types';
import type { Ask } from '../ui/useDialog';
import { JobsDrawer } from './JobsDrawer';
import { useRunningJobCount } from './useJobs';
import './jobs.css';

export function JobsButton({
  server,
  sessions,
  ask,
  openSession,
  openRequest,
  onRequestClose,
}: {
  server?: string;
  sessions: CachedSession[];
  ask: Ask;
  openSession: (session: CachedSession) => void;
  openRequest?: { server: string; thread: string };
  onRequestClose?: () => void;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [scope, setScope] = useState<{ server: string; thread?: string }>();
  const [revision, setRevision] = useState(0);
  const activeServer = scope?.server ?? server;
  const count = useRunningJobCount(activeServer, revision);
  const refreshCount = () => setRevision((v) => v + 1);
  useEffect(() => {
    if (!openRequest) return;
    setScope({ server: openRequest.server, thread: openRequest.thread });
    setOpen(true);
    setRevision((v) => v + 1);
  }, [openRequest]);
  const close = () => {
    setScope(undefined);
    onRequestClose?.();
    setOpen(false);
  };
  return (
    <Popover.Root
      open={open}
      onOpenChange={(next) => {
        if (next) refreshCount();
        else {
          setScope(undefined);
          onRequestClose?.();
        }
        setOpen(next);
      }}
    >
      <Popover.Trigger asChild>
        <button
          type="button"
          className="jobs-trigger"
          disabled={!activeServer}
          aria-label={count ? t('Background Jobs, {count} running', { count }) : t('Background Jobs')}
          title={activeServer ? t('Background Jobs') : t('Select a server to view background jobs')}
        >
          <ListTodo size={13} />
          {t('Jobs')}
          {count > 0 && <span className="jobs-badge">{count}</span>}
        </button>
      </Popover.Trigger>
      {activeServer && (
        <Popover.Portal>
          <Popover.Content
            className="jobs-drawer"
            side="top"
            align="end"
            sideOffset={8}
            collisionPadding={12}
            aria-labelledby="background-jobs-title"
            onInteractOutside={(event) => event.preventDefault()}
          >
            <JobsDrawer
              server={activeServer}
              thread={scope?.thread}
              sessions={sessions}
              ask={ask}
              onClearThread={() => setScope((current) => (current ? { server: current.server } : current))}
              openSession={(session) => {
                close();
                openSession(session);
              }}
              refreshCount={refreshCount}
            />
          </Popover.Content>
        </Popover.Portal>
      )}
    </Popover.Root>
  );
}
