import { expect, it } from 'vitest';
import { emptyTiming } from '../bridge/session';
import type { HistoryPage, SessionEvent, ToolItem } from '../bridge/types';
import { reduceBatch } from './batch';
import { mergeHistory } from './history';
import { initialChat, reduceEvent } from './state';

const session = {
  id: 'thread',
  title: '',
  cwd: '/project',
  created_at: 0,
  updated_at: 0,
  archived: false,
  state: 'idle',
};
const chat = () =>
  initialChat(
    session,
    'dev',
    {
      mode: 'agent',
      model: 'model',
      effort: null,
      full_access: false,
      approval_policy: 'on-request',
      reviewer: 'user',
    },
    [],
  );
const tool: ToolItem = {
  id: 'item',
  kind: 'webSearch',
  title: 'Search the web',
  status: 'inProgress',
  output: '',
  changes: [],
};
const page = (tool: ToolItem): HistoryPage => ({
  session,
  next_cursor: null,
  turns: [
    {
      id: 'turn',
      status: 'inProgress',
      timing: emptyTiming(),
      items: [{ id: tool.id, kind: tool.kind, text: '', client_id: null, sent_at: null, phase: null, tool }],
    },
  ],
});

const runningMcp = { ...tool, kind: 'mcpToolCall', title: 'MCP tool' };
const turnStarted: SessionEvent = { type: 'turn_started', id: 'turn', timing: emptyTiming() };
const mcpStarted: SessionEvent = { type: 'tool_changed', turn_id: 'turn', item: runningMcp };
const progress = (message: string) =>
  ({ type: 'mcp_tool_progress', thread_id: session.id, turn_id: 'turn', item_id: tool.id, message }) as const;

it('updates only the matching in-flight MCP item and keeps the final tool output independent', () => {
  const initial = reduceBatch(chat(), [turnStarted, progress('before start')]);
  expect(initial.messages).toEqual([]);
  expect(initial.mcpProgress.size).toBe(0);
  const nonMcp = reduceBatch(initial, [{ ...mcpStarted, item: tool }, progress('for a different tool kind')]);
  expect(nonMcp.mcpProgress.size).toBe(0);
  const live = reduceBatch(nonMcp, [
    mcpStarted,
    progress('First step'),
    progress('Second step'),
    { ...progress('wrong thread'), thread_id: 'other-thread' },
    { ...progress('wrong turn'), turn_id: 'older-turn' },
    { ...progress('wrong item'), item_id: 'other-item' },
  ]);
  expect([...live.mcpProgress]).toEqual([[tool.id, 'Second step']]);
  expect(live.messages).toHaveLength(1);
  expect(live.messages[0].tool?.output).toBe('');
  expect(reduceEvent(live, progress('Second step'))).toBe(live);

  const complete = { ...runningMcp, status: 'completed', output: 'MCP result' };
  const done = reduceBatch(live, [{ ...mcpStarted, item: complete }, progress('late update')]);
  expect(done.messages[0].tool?.output).toBe('MCP result');
  expect(done.mcpProgress.size).toBe(0);
  expect(mergeHistory(live, page(complete)).mcpProgress.size).toBe(0);
});

it('clears MCP progress when a turn ends or an environment recovers', () => {
  const active = reduceBatch(chat(), [turnStarted, mcpStarted, progress('Working')]);
  const recovering = reduceBatch(active, [
    { type: 'environment_changed', state: { status: 'recovering', reason: 'lost connection' } },
    progress('late update'),
    { type: 'environment_changed', state: { status: 'ready' } },
  ]);
  expect(recovering.mcpProgress.size).toBe(0);
  const complete = reduceBatch(active, [
    { type: 'turn_completed', id: 'turn', timing: emptyTiming(), outcome: { status: 'interrupted' } },
    progress('late update'),
  ]);
  expect(complete.mcpProgress.size).toBe(0);
});

it('bounds retained progress for concurrent in-flight MCP items', () => {
  const items = Array.from({ length: 65 }, (_, index) => {
    const id = String(index);
    return [
      { ...mcpStarted, item: { ...runningMcp, id } },
      { ...progress(`Step ${index}`), item_id: id },
    ];
  });
  const live = reduceBatch(chat(), [turnStarted, ...items.flat()]);
  expect(live.messages).toHaveLength(65);
  expect(live.mcpProgress.size).toBe(64);
  expect(live.mcpProgress.get('0')).toBeUndefined();
  expect(live.mcpProgress.get('64')).toBe('Step 64');
});

it('restores completed tools during an active turn without regressing to stale running history', () => {
  const running = reduceEvent(chat(), { type: 'tool_changed', turn_id: 'turn', item: tool });
  const complete = {
    ...tool,
    status: 'completed',
    input: 'Rust',
    links: [{ title: 'Rust', url: 'https://www.rust-lang.org/' }],
  };
  const restored = mergeHistory(running, page(complete));
  expect(restored.messages[0].tool).toMatchObject(complete);
  expect(mergeHistory(restored, page(tool)).messages[0].tool).toEqual(restored.messages[0].tool);
});

it('preserves streamed output across missing aggregates and accepts a final aggregate once', () => {
  const command = { ...tool, kind: 'commandExecution', title: 'Command' };
  let state = reduceEvent(chat(), { type: 'tool_changed', turn_id: 'turn', item: command });
  state = reduceEvent(state, { type: 'tool_output', turn_id: 'turn', item_id: tool.id, text: 'hello world' });
  expect(mergeHistory(state, page({ ...command, output: 'hello' })).messages[0].tool?.output).toBe('hello world');
  state = reduceEvent(state, { type: 'tool_changed', turn_id: 'turn', item: { ...command, status: 'completed' } });
  expect(state.messages[0].tool?.output).toBe('hello world');
  expect(mergeHistory(state, page({ ...command, status: 'completed' })).messages[0].tool?.output).toBe('hello world');
  state = reduceEvent(state, {
    type: 'tool_changed',
    turn_id: 'turn',
    item: { ...command, status: 'completed', output: 'final' },
  });
  expect(state.messages[0].tool?.output).toBe('final');
});

it('releases duplicate inline output when history provides a source for a finished command', () => {
  const failure = { ...tool, kind: 'commandExecution', status: 'failed', output: 'fixture failure' };
  const source = { session: session.id, turn: 'turn', item: tool.id, cursor: 'items-before' };
  const restored = { ...failure, output: '', output_source: source };
  let state = reduceEvent(chat(), { type: 'tool_changed', turn_id: 'turn', item: failure });
  expect(state.messages[0].tool?.output).toBe(failure.output);
  state = mergeHistory(state, page(restored));
  expect(state.messages[0].tool).toMatchObject({ status: 'failed', output: '', output_source: source });

  state = reduceEvent(state, { type: 'tool_output', turn_id: 'turn', item_id: tool.id, text: 'fixture failure' });
  expect(state.messages[0].tool?.output).toBe('');
  state = mergeHistory(state, page({ ...failure, status: 'inProgress' }));
  state = reduceEvent(state, { type: 'tool_changed', turn_id: 'turn', item: { ...failure, output: '' } });
  expect(state.messages[0].tool).toMatchObject({ status: 'failed', output: '', output_source: source });

  const updated = { ...failure, output: 'revised final aggregate' };
  state = reduceEvent(state, { type: 'tool_changed', turn_id: 'turn', item: updated });
  expect(state.messages[0].tool?.output).toBe(updated.output);
  expect(state.messages[0].tool?.output_source).toBeUndefined();
});

it('keeps read metadata from the authoritative command record during live and history updates', () => {
  const command = { ...tool, kind: 'commandExecution', title: 'cat fixture.txt' };
  const read = { ...command, read_files: [{ name: 'fixture.txt', path: '/project/fixture.txt' }] };
  const live = reduceEvent(chat(), { type: 'tool_changed', turn_id: 'turn', item: read });
  expect(live.messages[0].tool?.read_files).toEqual(read.read_files);

  const finalRead = { ...read, status: 'completed' };
  const fromHistory = mergeHistory(chat(), page(finalRead));
  expect(fromHistory.messages[0].tool?.read_files).toEqual(read.read_files);
  expect(mergeHistory(fromHistory, page(command)).messages[0].tool?.read_files).toEqual(read.read_files);

  const finalCommand = { ...command, status: 'completed' };
  expect(mergeHistory(live, page(finalCommand)).messages[0].tool?.read_files).toBeUndefined();
  const finalized = reduceEvent(live, { type: 'tool_changed', turn_id: 'turn', item: finalCommand });
  expect(mergeHistory(finalized, page(read)).messages[0].tool?.read_files).toBeUndefined();
});

it('merges a repeated subagent activity and the reopened copy by their scoped ID', () => {
  const source = { session: 'thread', turn: 'turn', item: 'native-id', cursor: null };
  const completion: ToolItem = {
    ...tool,
    id: 'parent/turn/child/completed',
    kind: 'subAgentActivity',
    title: 'Subagent · /root/reviewer',
    status: 'completed',
  };
  const resolved = { ...completion, output_source: source };
  const peer = { ...completion, id: 'parent/turn/helper/completed', title: 'Subagent · /root/helper' };
  const retry = { ...completion, id: 'parent/next-turn/child/completed', status: 'interrupted' };
  const state = reduceBatch(
    chat(),
    [completion, resolved, peer, completion, retry].map((item) => ({
      type: 'tool_changed' as const,
      turn_id: item === retry ? 'next-turn' : 'turn',
      item,
    })),
  );
  const history = mergeHistory(state, page(resolved));
  expect(history.messages.map((message) => message.id)).toEqual([retry.id, resolved.id, peer.id]);
  expect(history.messages.find((message) => message.id === resolved.id)?.tool?.output_source).toEqual(source);
  expect(history.messages.find((message) => message.id === retry.id)?.tool?.status).toBe('interrupted');
});
