import { expect, test } from 'vitest';
import type { Job, JobOutputRecord } from '../bridge/types';
import { appendJobPage, createJobOutput, jobStatus } from './useJobs';

const job = (id: string, state = 'running'): Job => ({
  id,
  process_id: 'proc',
  kind: 'command',
  channel: 'channel',
  thread: null,
  cwd: '/workspace',
  state,
  exit_code: null,
  created_at: 100,
  updated_at: 100,
  output_truncated: false,
});

test('appending a page preserves order, updates overlaps, and advances the cursor', () => {
  const first = { jobs: [job('c'), job('b')], next_cursor: '100:b' };
  const terminal = job('b', 'completed');
  const second = { jobs: [terminal, job('a')], next_cursor: null };
  expect(appendJobPage(first, second)).toEqual({ jobs: [job('c'), terminal, job('a')], next_cursor: null });
});

test.each([
  ['starting', 'Starting', true],
  ['running', 'Running', true],
  ['completed', 'Completed', false],
  ['failed', 'Failed', false],
  ['cancelled', 'Cancelled', false],
  ['unknown', 'Unknown', false],
  ['unexpected', 'Unknown', false],
] as const)('decodes %s into a display label and polling state', (state, label, active) => {
  expect(jobStatus(state)).toEqual({ label, active });
});

test('output advances its cursor, keeps split text per stream, and drains terminal pages', () => {
  const output = createJobOutput();
  const record = (seq: number, stream: string, bytes: string): JobOutputRecord => ({
    processId: 'proc',
    seq,
    stream,
    chunk: btoa(bytes),
  });
  expect(output.append({ job: job('a'), chunks: [], next_cursor: 0 }).delay).toBeGreaterThan(0);
  expect(
    output.append({
      job: job('a'),
      chunks: [record(1, 'stdout', '\xe2\x82'), record(2, 'stderr', 'error: ')],
      next_cursor: 15,
    }),
  ).toEqual({ after: 15, text: 'error: ', delay: 0 });
  const completed = job('a', 'completed');
  expect(
    output.append({
      job: completed,
      chunks: [record(3, 'stdout', '\xac\n')],
      next_cursor: 22,
    }),
  ).toEqual({ after: 22, text: 'error: €\n', delay: 0 });
  expect(output.append({ job: completed, chunks: [], next_cursor: 22 })).toEqual({
    after: 22,
    text: 'error: €\n',
    delay: null,
  });
});
