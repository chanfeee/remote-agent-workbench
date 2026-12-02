import { useCallback, useEffect, useState } from 'react';
import { call, failure } from '../bridge/client';
import type { Job, JobsPage, JobOutputPage } from '../bridge/types';

type Filter = 'running' | undefined;
type PageRequest = { state: Filter; thread?: string; cursor?: string };
const emptyPage: JobsPage = { jobs: [], next_cursor: null };

export function jobStatus(state: string) {
  switch (state) {
    case 'starting':
      return { label: 'Starting' as const, active: true };
    case 'running':
      return { label: 'Running' as const, active: true };
    case 'completed':
      return { label: 'Completed' as const, active: false };
    case 'failed':
      return { label: 'Failed' as const, active: false };
    case 'cancelled':
      return { label: 'Cancelled' as const, active: false };
    default:
      return { label: 'Unknown' as const, active: false };
  }
}

export function appendJobPage(previous: JobsPage, incoming: JobsPage): JobsPage {
  const jobs = new Map(previous.jobs.map((job) => [job.id, job]));
  for (const job of incoming.jobs) jobs.set(job.id, job);
  return { jobs: [...jobs.values()], next_cursor: incoming.next_cursor };
}

export function useJobs(server: string, thread?: string) {
  const [request, setRequest] = useState<PageRequest>({ state: undefined, thread });
  const [result, setResult] = useState<{ request: PageRequest; page: JobsPage; error?: string }>();
  const page =
    result && result.request.state === request.state && result.request.thread === request.thread
      ? result.page
      : emptyPage;
  const loading = request !== result?.request;

  useEffect(() => {
    setRequest((current) => (current.thread === thread ? current : { state: current.state, thread }));
  }, [thread]);

  useEffect(() => {
    let active = true;
    void call('jobs_list', { server, ...request }).then(
      (incoming) => {
        if (active) {
          setResult((previous) => ({
            request,
            page: request.cursor ? appendJobPage(previous?.page ?? emptyPage, incoming) : incoming,
          }));
        }
      },
      (error) => {
        if (active) {
          setResult((previous) => ({
            request,
            page: previous && previous.request.state === request.state ? previous.page : emptyPage,
            error: failure(error).message,
          }));
        }
      },
    );
    return () => {
      active = false;
    };
  }, [server, request]);

  const updateJob = useCallback((job: Job) => {
    setResult((previous) => {
      if (!previous) return previous;
      const jobs = previous.page.jobs.flatMap((entry) => {
        if (entry.id !== job.id) return [entry];
        return previous.request.state === 'running' && !jobStatus(job.state).active ? [] : [job];
      });
      return { ...previous, page: { ...previous.page, jobs } };
    });
  }, []);

  return {
    page,
    loading,
    error: loading ? undefined : result?.error,
    filter: request.state,
    setFilter: (state: Filter) => setRequest({ state, thread }),
    refresh: () => setRequest({ state: request.state, thread }),
    loadMore: () => {
      if (page.next_cursor) setRequest({ state: request.state, thread, cursor: page.next_cursor });
    },
    updateJob,
  };
}

export function useRunningJobCount(server: string | undefined, refresh: number) {
  const [count, setCount] = useState(0);
  useEffect(() => {
    if (!server) {
      setCount(0);
      return;
    }
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    let retryDelay = 10_000;
    async function poll(server: string) {
      try {
        let total = 0;
        let cursor: string | undefined;
        do {
          const page: JobsPage = await call('jobs_list', {
            server,
            state: 'running',
            limit: 200,
            cursor,
            cachedOnly: true,
          });
          if (!active) return;
          total += page.jobs.length;
          cursor = page.next_cursor ?? undefined;
        } while (cursor);
        setCount(total);
        retryDelay = 10_000;
      } catch {
        if (!active) return;
        setCount(0);
        timer = setTimeout(() => void poll(server), retryDelay);
        retryDelay = Math.min(retryDelay * 2, 30_000);
        return;
      }
      timer = setTimeout(() => void poll(server), 10_000);
    }
    void poll(server);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [server, refresh]);
  return server ? count : 0;
}

export function createJobOutput() {
  const decoders = new Map<string, TextDecoder>();
  let after = 0;
  let text = '';
  return {
    append(page: JobOutputPage) {
      for (const { stream, chunk } of page.chunks) {
        let decoder = decoders.get(stream);
        if (!decoder) {
          decoder = new TextDecoder();
          decoders.set(stream, decoder);
        }
        const bytes = Uint8Array.from(atob(chunk), (byte) => byte.charCodeAt(0));
        text += decoder.decode(bytes, { stream: true });
      }
      const advanced = page.next_cursor > after;
      const active = jobStatus(page.job.state).active;
      if (!advanced && !active) {
        for (const decoder of decoders.values()) text += decoder.decode();
        decoders.clear();
      }
      after = page.next_cursor;
      return { after, text, delay: advanced ? 0 : active ? 1200 : null };
    },
  };
}

export function useJobOutput(server: string, id: string, refresh: number, updateJob: (job: Job) => void) {
  const [result, setResult] = useState<{ job: Job; text: string }>();
  const [error, setError] = useState<string>();
  useEffect(() => {
    const output = createJobOutput();
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    let retryDelay = 2_000;
    setError(undefined);
    async function poll(after: number) {
      try {
        const page = await call('job_output', { server, id, after });
        if (!active) return;
        const next = output.append(page);
        retryDelay = 2_000;
        setError(undefined);
        setResult({ job: page.job, text: next.text });
        updateJob(page.job);
        if (next.delay !== null) timer = setTimeout(() => void poll(next.after), next.delay);
      } catch (error) {
        if (!active) return;
        const err = failure(error);
        setError(err.message);
        if (err.code === 'JOB_NOT_FOUND' || err.code === 'SERVICE_UPDATE_REQUIRED') return;
        timer = setTimeout(() => void poll(after), retryDelay);
        retryDelay = Math.min(retryDelay * 2, 10_000);
      }
    }
    void poll(0);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [server, id, refresh, updateJob]);
  return { result, error };
}
