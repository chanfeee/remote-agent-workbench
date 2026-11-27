import { expect, it, vi } from 'vitest';
import { SessionStreams } from './sessionStream';
import type { SessionDelivery } from './types';

const opening = { stream_id: 'incarnation', epoch: '3', checkpoint_seq: '9007199254740992' };
const position = BigInt(opening.checkpoint_seq);
const batch = (n: bigint, epoch = opening.epoch): SessionDelivery => ({
  kind: 'session_batch',
  stream_id: opening.stream_id,
  session_id: 'session',
  epoch,
  first_seq: (position + n).toString(),
  last_seq: (position + n).toString(),
  entries: [{ type: 'warning', message: 'Fixture' }],
});

it('applies only contiguous batches, coalesces ACKs, and fences old epochs', async () => {
  const streams = new SessionStreams();
  streams.register('session', opening);
  let release!: () => void;
  const ack = vi
    .fn(async () => {})
    .mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          release = resolve;
        }),
    );
  const apply = vi.fn();
  const resync = vi.fn(async () => {});
  const report = vi.fn();
  const receive = (event: SessionDelivery) => streams.receive(event, apply, ack, resync, report);
  await receive(batch(1n, '2'));
  await receive(batch(2n));
  expect(apply).not.toHaveBeenCalled();
  expect(ack).not.toHaveBeenCalled();
  expect(resync).toHaveBeenCalledExactlyOnceWith({
    streamId: opening.stream_id,
    epoch: opening.epoch,
    appliedThrough: position.toString(),
  });
  await Promise.all([receive(batch(1n)), receive(batch(1n)), receive(batch(2n)), receive(batch(3n))]);
  expect(apply.mock.calls.map(([event]) => event.first_seq)).toEqual(
    [1n, 2n, 3n].map((n) => (position + n).toString()),
  );
  expect(ack).toHaveBeenCalledTimes(1);
  expect(apply.mock.invocationCallOrder[0]).toBeLessThan(ack.mock.invocationCallOrder[0]);
  release();
  await Promise.resolve();
  expect(ack).toHaveBeenLastCalledWith({
    streamId: opening.stream_id,
    epoch: opening.epoch,
    appliedThrough: (position + 3n).toString(),
  });
  expect(report).not.toHaveBeenCalled();
});

it('retries a failed commit without acknowledging it or consuming its sequence', async () => {
  const streams = new SessionStreams();
  streams.register('session', opening);
  const error = new Error('Commit failed');
  const apply = vi.fn().mockRejectedValueOnce(error);
  const ack = vi.fn(async () => {});
  const resync = vi.fn(async () => {});
  const report = vi.fn();
  await streams.receive(batch(1n), apply, ack, resync, report);
  expect(ack).not.toHaveBeenCalled();
  expect(report).toHaveBeenCalledWith(error);
  await streams.receive(batch(1n), apply, ack, resync, report);
  expect(ack).toHaveBeenCalledOnce();
  expect(resync).not.toHaveBeenCalled();
});
