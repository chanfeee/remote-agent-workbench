import { useI18n } from '../i18n';
import { ListTodo } from 'lucide-react';
import { Popover } from 'radix-ui';
import { useState } from 'react';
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
}: {
  server?: string;
  sessions: CachedSession[];
  ask: Ask;
  openSession: (session: CachedSession) => void;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [revision, setRevision] = useState(0);
  const count = useRunningJobCount(server, revision);
  const refreshCount = () => setRevision((v) => v + 1);
  return (
    <Popover.Root
      open={open}
      onOpenChange={(next) => {
        if (next) refreshCount();
        setOpen(next);
      }}
    >
      <Popover.Trigger asChild>
        <button
          type="button"
          className="jobs-trigger"
          disabled={!server}
          aria-label={count ? t('Background Jobs, {count} running', { count }) : t('Background Jobs')}
          title={server ? t('Background Jobs') : t('Select a server to view background jobs')}
        >
          <ListTodo size={13} />
          {t('Jobs')}
          {count > 0 && <span className="jobs-badge">{count}</span>}
        </button>
      </Popover.Trigger>
      {server && (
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
              server={server}
              sessions={sessions}
              ask={ask}
              openSession={(session) => {
                setOpen(false);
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
