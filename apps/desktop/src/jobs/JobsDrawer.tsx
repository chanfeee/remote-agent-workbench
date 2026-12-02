import { t as translateNow, translate, useI18n } from '../i18n';
import { X } from 'lucide-react';
import { Popover } from 'radix-ui';
import { useId, useLayoutEffect, useRef, useState } from 'react';
import { call, failure } from '../bridge/client';
import type { CachedSession, Job } from '../bridge/types';
import { IconButton } from '../ui/controls';
import type { Ask } from '../ui/useDialog';
import { jobStatus, useJobOutput, useJobs } from './useJobs';

export function JobsDrawer({
  server,
  thread,
  sessions,
  ask,
  onClearThread,
  openSession,
  refreshCount,
}: {
  server: string;
  thread?: string;
  sessions: CachedSession[];
  ask: Ask;
  onClearThread: () => void;
  openSession: (session: CachedSession) => void;
  refreshCount: () => void;
}) {
  const { locale, t } = useI18n();
  const list = useJobs(server, thread);
  const [selected, setSelected] = useState<Job>();
  const [revision, setRevision] = useState(0);
  const filterId = useId();
  const sessionFor = (job: Job) => sessions.find((entry) => entry.server === server && entry.session.id === job.thread);
  const session = selected ? sessionFor(selected) : undefined;
  return (
    <>
      <header className="jobs-header">
        <div className="jobs-heading">
          <h2 id="background-jobs-title">{t('Background Jobs')}</h2>
          <span title={server}>{server}</span>
        </div>
        <button
          type="button"
          disabled={!selected && list.loading}
          onClick={() => {
            list.refresh();
            refreshCount();
            if (selected) setRevision((v) => v + 1);
          }}
        >
          {t('Refresh')}
        </button>
        <Popover.Close asChild>
          <IconButton label={t('Close background jobs')}>
            <X size={14} />
          </IconButton>
        </Popover.Close>
      </header>
      {selected ? (
        <JobOutput
          key={selected.id}
          server={server}
          initialJob={selected}
          revision={revision}
          ask={ask}
          updateJob={list.updateJob}
          back={() => setSelected(undefined)}
          openSession={session ? () => openSession(session) : undefined}
        />
      ) : (
        <>
          <div className="jobs-toolbar">
            {thread && (
              <>
                <span className="jobs-session-filter">
                  {t('Showing jobs for {session}', {
                    session:
                      sessions.find((entry) => entry.server === server && entry.session.id === thread)?.session.title ??
                      thread,
                  })}
                </span>
                <button type="button" onClick={onClearThread}>
                  {t('Show all jobs')}
                </button>
              </>
            )}
            <label htmlFor={filterId}>{t('State')}</label>
            <select
              id={filterId}
              value={list.filter ?? 'all'}
              onChange={(event) => list.setFilter(event.target.value === 'running' ? 'running' : undefined)}
            >
              <option value="all">{t('All')}</option>
              <option value="running">{t('Running')}</option>
            </select>
          </div>
          <div className="jobs-list" aria-busy={list.loading}>
            {list.error && <p role="alert">{translate(locale, list.error)}</p>}
            {!list.error && !list.page.jobs.length && (
              <p role="status">{list.loading ? t('Loading jobs…') : t('No background jobs.')}</p>
            )}
            <ul>
              {list.page.jobs.map((job) => {
                const title = sessionFor(job)?.session.title || job.cwd || job.process_id;
                return (
                  <li key={job.id}>
                    <button type="button" onClick={() => setSelected(job)} title={job.process_id}>
                      <span className="jobs-row-info">
                        <strong>{title}</strong>
                        <span>{new Date(job.created_at * 1000).toLocaleString()}</span>
                      </span>
                      <JobState job={job} />
                    </button>
                  </li>
                );
              })}
            </ul>
            {list.page.next_cursor && (
              <button className="jobs-more" type="button" disabled={list.loading} onClick={list.loadMore}>
                {list.loading ? t('Loading…') : t('Load more')}
              </button>
            )}
          </div>
        </>
      )}
    </>
  );
}

function JobState({ job }: { job: Job }) {
  const { t } = useI18n();
  const status = jobStatus(job.state);
  return (
    <span
      className="jobs-state"
      data-active={status.active}
      title={job.exit_code == null ? undefined : t('Exit code {code}', { code: job.exit_code })}
    >
      {t(status.label)}
    </span>
  );
}

function JobOutput({
  server,
  initialJob,
  revision,
  ask,
  updateJob,
  back,
  openSession,
}: {
  server: string;
  initialJob: Job;
  revision: number;
  ask: Ask;
  updateJob: (job: Job) => void;
  back: () => void;
  openSession?: () => void;
}) {
  const { locale, t } = useI18n();
  const { result, error } = useJobOutput(server, initialJob.id, revision, updateJob);
  const job = result?.job ?? initialJob;
  const [cancel, setCancel] = useState<'idle' | 'pending' | 'sent'>('idle');
  const [cancelError, setCancelError] = useState<string>();
  const log = useRef<HTMLPreElement>(null);
  const follow = useRef(true);
  useLayoutEffect(() => {
    if (follow.current && log.current) log.current.scrollTop = log.current.scrollHeight;
  }, [result?.text]);

  async function cancelJob() {
    setCancel('pending');
    setCancelError(undefined);
    const choice = await ask({
      title: 'Cancel background job?',
      message: () =>
        translateNow('Send a termination request to {process} on {server}.', { process: job.process_id, server }),
      choices: ['Cancel job'],
      cancelLabel: 'Keep running',
    });
    if (choice !== 'Cancel job') {
      setCancel('idle');
      return;
    }
    try {
      await call('job_cancel', { server, id: job.id });
      setCancel('sent');
    } catch (error) {
      setCancelError(failure(error).message);
      setCancel('idle');
    }
  }

  return (
    <>
      <div className="jobs-toolbar">
        <button type="button" onClick={back}>
          {t('Back to jobs')}
        </button>
        <JobState job={job} />
        <span className="jobs-spacer" />
        {openSession && (
          <button type="button" onClick={openSession}>
            {t('Open session')}
          </button>
        )}
        {jobStatus(job.state).active && (
          <button type="button" disabled={cancel !== 'idle'} onClick={() => void cancelJob()}>
            {cancel === 'sent' ? t('Cancellation requested') : t('Cancel')}
          </button>
        )}
      </div>
      <div className="jobs-output-title" title={job.process_id}>
        {job.cwd || job.process_id}
      </div>
      {cancelError && <p role="alert">{translate(locale, cancelError)}</p>}
      {error && <p role="alert">{translate(locale, error)}</p>}
      {job.output_truncated && <p role="status">{t('The server reached its output storage limit for this job.')}</p>}
      <pre
        className="jobs-output"
        aria-label={t('Job output')}
        tabIndex={0}
        ref={log}
        onScroll={(event) => {
          const { scrollHeight, scrollTop, clientHeight } = event.currentTarget;
          follow.current = scrollHeight - scrollTop - clientHeight < 24;
        }}
      >
        {result ? result.text || t('No output yet.') : error ? '' : t('Loading output…')}
      </pre>
    </>
  );
}
