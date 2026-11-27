import { expect, it, vi } from 'vitest';
import { call } from '../bridge/client';
import { ChatStore } from '../chat/store';
import { prepareSession } from './sessionOpening';

vi.mock('../bridge/client', () => ({
  call: vi.fn(),
  failure: (error: unknown) => error,
  operationId: () => 'operation',
}));

it('preserves confirmed choices when trust, MCP conflicts and takeover occur in sequence', async () => {
  vi.mocked(call)
    .mockResolvedValueOnce({
      status: 'trust',
      preparation: 'prepared',
      path: '/project',
      names: ['tools'],
      user_names: [],
    } as never)
    .mockRejectedValueOnce({ code: 'MCP_NAME_CONFLICT', message: 'Duplicate project tools.' })
    .mockRejectedValueOnce({ code: 'SESSION_IN_USE', message: 'Already open.' })
    .mockResolvedValueOnce({
      status: 'open',
      session: { id: 'session' },
      stream_id: 'stream',
      epoch: '2',
      checkpoint_seq: '7',
    } as never)
    .mockResolvedValueOnce(undefined);
  const store = new ChatStore();
  const ask = vi
    .fn()
    .mockResolvedValueOnce('Trust and continue')
    .mockResolvedValueOnce('Use local')
    .mockResolvedValueOnce('Take over');
  const register = vi.fn();
  const workspace = { id: 'workspace', server: 'dev', path: '/project' };
  const opened = await prepareSession(
    {
      connect: async () => workspace,
      chats: { store, register, loadHistory: vi.fn().mockResolvedValue(undefined) },
      dialog: { ask },
      refresh: async () => {},
      report: vi.fn(),
    },
    'dev',
    'session',
    '/project',
  );
  expect(ask.mock.calls.map(([prompt]) => prompt.title)).toEqual([
    'Trust project MCP servers?',
    'Choose MCP configuration',
    'Take over this session?',
  ]);
  expect(call).toHaveBeenNthCalledWith(2, 'session_trust', {
    operationId: 'operation',
    preparation: 'prepared',
    accept: true,
  });
  expect(call).toHaveBeenNthCalledWith(4, 'session_open', {
    operationId: 'operation',
    input: { server: 'dev', path: '/project', resume: 'session', takeover: true, mcp_source: 'local' },
  });
  expect(opened).toEqual({ workspace, id: 'session' });
  expect(register).toHaveBeenCalledOnce();
  expect(call).toHaveBeenLastCalledWith('session_stream_ready', { streamId: 'stream', epoch: '2', checkpointSeq: '7' });
  expect(register.mock.invocationCallOrder[0]).toBeLessThan(vi.mocked(call).mock.invocationCallOrder[4]);
  store.dispose();
});

it('does not offer takeover when resuming a new-window target that became occupied', async () => {
  vi.mocked(call).mockReset().mockRejectedValueOnce({ code: 'SESSION_IN_USE', message: 'Already open.' });
  const store = new ChatStore();
  const ask = vi.fn();
  await expect(
    prepareSession(
      {
        connect: async () => ({ id: 'workspace', server: 'dev', path: '/project' }),
        chats: { store, register: vi.fn(), loadHistory: vi.fn().mockResolvedValue(undefined) },
        dialog: { ask },
        refresh: async () => {},
        report: vi.fn(),
      },
      'dev',
      'session',
      '/project',
      false,
    ),
  ).rejects.toMatchObject({ code: 'SESSION_IN_USE' });
  expect(ask).not.toHaveBeenCalled();
  expect(call).toHaveBeenCalledOnce();
  store.dispose();
});

it.each(['MCP_NAME_CONFLICT', 'SESSION_IN_USE'])('stops if %s remains after confirmation', async (code) => {
  vi.mocked(call).mockReset().mockRejectedValue({ code, message: 'Still unavailable.' });
  const store = new ChatStore();
  const ask = vi.fn(async () => (code === 'MCP_NAME_CONFLICT' ? 'Use local' : 'Take over'));
  const register = vi.fn();
  await expect(
    prepareSession(
      {
        connect: async () => ({ id: 'workspace', server: 'dev', path: '/project' }),
        chats: { store, register, loadHistory: vi.fn().mockResolvedValue(undefined) },
        dialog: { ask },
        refresh: async () => {},
        report: vi.fn(),
      },
      'dev',
      'session',
      '/project',
    ),
  ).rejects.toMatchObject({ code });
  expect(ask).toHaveBeenCalledOnce();
  expect(call).toHaveBeenCalledTimes(2);
  expect(register).not.toHaveBeenCalled();
  store.dispose();
});

it('returns an activated session while its first history page is still pending', async () => {
  const workspace = { id: 'workspace', server: 'dev', path: '/project' };
  const services = {
    connect: async () => workspace,
    chats: { store: new ChatStore(), register: vi.fn(), loadHistory: vi.fn(() => new Promise<void>(() => {})) },
    dialog: { ask: vi.fn() },
    refresh: async () => {},
    report: vi.fn(),
  };
  vi.mocked(call)
    .mockReset()
    .mockResolvedValueOnce({
      status: 'open',
      session: { id: 'session' },
      stream_id: 'stream',
      epoch: '1',
      checkpoint_seq: '0',
    } as never)
    .mockResolvedValueOnce(undefined);
  await expect(prepareSession(services, 'dev', 'session', '/project')).resolves.toEqual({ workspace, id: 'session' });
  expect(services.chats.loadHistory).toHaveBeenCalledWith('session');
});
