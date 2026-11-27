import { expect, it, vi } from 'vitest';
import type { AppEvent, ShellEvent } from '../bridge/types';
import { mountTerminalConsumer } from './TerminalPanel';

const bridge = vi.hoisted(() => ({
  deliver: (_event: AppEvent): void | Promise<void> => {},
}));
vi.mock('../bridge/client', () => ({
  listen: (listener: typeof bridge.deliver) => {
    bridge.deliver = listener;
  },
}));

const output = (...bytes: number[]): ShellEvent => ({ type: 'output', bytes });
const deliver = (id: string, event: ShellEvent) => bridge.deliver({ kind: 'terminal', id, event });

it('drains each pre-mount event before live arrivals and settles every delivery', async () => {
  const id = 'mount';
  const first = output(0, 255);
  const second = output(195, 169);
  const third = output(10);
  const closed: ShellEvent = { type: 'closed', code: 0 };
  const preMount = [deliver(id, first), deliver(id, second)];
  let written!: () => void;
  const firstWrite = new Promise<void>((resolve) => {
    written = resolve;
  });
  const seen: ShellEvent[] = [];
  const report = vi.fn();
  const unmount = mountTerminalConsumer(
    id,
    async (event) => {
      seen.push(event);
      if (event === first) await firstWrite;
    },
    report,
  );
  const duringDrain = [deliver(id, third), deliver(id, closed)];
  expect(seen).toEqual([first]);
  written();
  await Promise.all([...preMount, ...duringDrain]);
  expect(seen).toEqual([first, second, third, closed]);
  expect(report).not.toHaveBeenCalled();
  unmount();
});

it('settles both active and pending deliveries when the terminal unmounts', async () => {
  const id = 'unmount';
  const first = deliver(id, output(11));
  const second = deliver(id, { type: 'closed', code: null });
  let written!: () => void;
  const write = new Promise<void>((resolve) => {
    written = resolve;
  });
  const consume = vi.fn(() => write);
  const unmount = mountTerminalConsumer(id, consume, vi.fn());
  unmount();
  await Promise.all([first, second]);
  written();
  await write;
  expect(consume).toHaveBeenCalledExactlyOnceWith(output(11));
});
