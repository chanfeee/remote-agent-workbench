import { useState } from 'react';
import { expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import { emptyTiming } from '../../src/bridge/session';
import type { HistoryPage, ToolItem, ToolOutputSource } from '../../src/bridge/types';
import { Conversation } from '../../src/chat/Conversation';
import { mergeHistory } from '../../src/chat/history';
import { initialChat, reduceBatch } from '../../src/chat/state';
import { opened } from './app-fixture';
import { render } from './render';

vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: vi.fn(),
}));
const invoke = vi.mocked(call);

const turn = 'active';
const command: ToolItem = {
  id: 'command',
  kind: 'commandExecution',
  title: 'printf hello',
  input: 'printf hello',
  status: 'inProgress',
  output: '',
  changes: [],
};
const commandEvent = (item: ToolItem, turn_id = turn) => ({ type: 'tool_changed', turn_id, item }) as const;
const start = (id: string) => ({ type: 'turn_started', id, timing: emptyTiming() }) as const;
const patch = { path: 'same.txt', diff: '@@ -1 +1 @@\n-before\n+after\n' };
const secondPatch = { ...patch, diff: '@@ -1 +1 @@\n-after\n+later\n' };

it('expands once with click or keyboard and keeps the original details during live and restored updates', async () => {
  const onDiff = vi.fn();
  const onOpen = vi.fn(async () => {});
  const report = vi.fn();
  const original = reduceBatch(initialChat(opened.session, 'fixture', opened.settings, []), [
    start(turn),
    commandEvent(command),
  ]);
  const read: ToolItem = {
    ...command,
    id: 'read',
    status: 'completed',
    title: 'cat older.txt',
    input: 'cat older.txt',
    read_files: [{ name: 'older.txt', path: '/project/older #1.txt' }],
    output: 'Older content',
  };
  const history: HistoryPage = {
    session: opened.session,
    turns: [
      {
        id: turn,
        status: 'inProgress',
        timing: emptyTiming(),
        items_before: false,
        items: [read, command].map((tool) => ({
          id: tool.id,
          kind: tool.kind,
          text: '',
          client_id: null,
          sent_at: null,
          phase: null,
          tool,
        })),
      },
    ],
    next_cursor: null,
  };

  function Fixture() {
    const [state, setState] = useState(original);
    return (
      <>
        <button
          onClick={() => {
            setState((current) =>
              reduceBatch(current, [{ type: 'tool_output', turn_id: turn, item_id: command.id, text: 'streamed' }]),
            );
          }}
        >
          Stream output
        </button>
        <button onClick={() => setState((current) => mergeHistory(current, history, true))}>Load history</button>
        <button
          onClick={() => {
            setState((current) =>
              reduceBatch(current, [
                commandEvent({ ...command, status: 'failed', output: 'failure output', changes: [patch] }),
                commandEvent({ ...command, id: 'write', status: 'completed', changes: [secondPatch] }),
                {
                  type: 'message',
                  turn_id: turn,
                  item_id: 'reply',
                  phase: null,
                  text: 'Assistant reply',
                  complete: true,
                },
                commandEvent({
                  ...command,
                  id: 'search',
                  title: 'rg needle',
                  input: 'rg needle',
                  status: 'completed',
                }),
                commandEvent({
                  ...command,
                  id: 'web',
                  kind: 'webSearch',
                  title: 'Search the web · needle',
                  input: 'needle',
                  status: 'completed',
                }),
                start('next'),
                commandEvent({ ...command, id: 'next-command', status: 'completed' }, 'next'),
              ]),
            );
          }}
        >
          Finish and continue
        </button>
        <Conversation
          messages={state.messages}
          activeTurn={state.turn}
          turns={state.turns}
          onDiff={onDiff}
          onOpenFile={onOpen}
          report={report}
        />
      </>
    );
  }
  render(<Fixture />);
  let group = page.getByRole('button', { name: '1 command Running' });
  await expect.element(group).toHaveAttribute('aria-expanded', 'false');
  await expect.element(page.getByText('printf hello', { exact: true })).not.toBeInTheDocument();
  await group.click();
  await expect.element(page.getByText('printf hello', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Stream output' }).click();
  await expect.element(page.getByText('streamed', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Load history' }).click();
  group = page.getByRole('button', { name: /1 command.*1 file read.*Running/ });
  await expect.element(group).toHaveAttribute('aria-expanded', 'true');
  await expect.element(page.getByText('Older content', { exact: true })).toBeVisible();
  await expect.element(page.getByText('streamed', { exact: true })).toBeVisible();
  await page.getByRole('link', { name: '/project/older #1.txt' }).click();
  expect(onOpen).toHaveBeenCalledExactlyOnceWith('/project/older%20%231.txt');

  await page.getByRole('button', { name: 'Finish and continue' }).click();
  group = page.getByRole('button', { name: /2 commands.*1 file read.*Failed/ });
  await expect.element(group).toHaveAttribute('aria-expanded', 'true');
  await expect.element(page.getByText('failure output', { exact: true })).toBeVisible();
  const search = page.getByRole('button', { name: /1 command.*1 web action/ });
  await expect.element(search).toHaveAttribute('aria-expanded', 'false');
  await search.click();
  await expect.element(page.getByText('rg needle', { exact: true })).toBeVisible();
  await expect.element(page.getByText('needle', { exact: true })).toBeVisible();
  await expect
    .element(page.getByRole('button', { name: '1 command', exact: true }))
    .toHaveAttribute('aria-expanded', 'false');
  await expect.element(page.getByText('Assistant reply', { exact: true })).toBeVisible();

  (group.element() as HTMLButtonElement).focus();
  await userEvent.keyboard(' ');
  await expect.element(group).toHaveAttribute('aria-expanded', 'false');
  await expect.element(page.getByText('failure output', { exact: true })).not.toBeInTheDocument();
  const links = page.getByRole('button', { name: 'same.txt', exact: true });
  await links.nth(0).click();
  await links.nth(1).click();
  expect(onDiff.mock.calls).toEqual([[{ ...patch, source: 'command' }], [{ ...secondPatch, source: 'command' }]]);
  (group.element() as HTMLButtonElement).focus();
  await userEvent.keyboard('{Enter}');
  await expect.element(group).toHaveAttribute('aria-expanded', 'true');
  await expect.element(page.getByText('failure output', { exact: true })).toBeVisible();
  expect(report).not.toHaveBeenCalled();
});

it('fetches only selected archived outputs and ignores an old session response after closing the group', async () => {
  invoke.mockReset();
  const source = (session: string, item: string): ToolOutputSource => ({ session, turn, item, cursor: null });
  const request = (session: string, item: string) => [
    'session_tool_output',
    { id: session, source: source(session, item), offset: 0 },
  ];
  const report = vi.fn();
  const onDiff = vi.fn();

  function Fixture() {
    const [session, setSession] = useState('original');
    const messages = Array.from({ length: session === 'original' ? 24 : 2 }, (_, index) => {
      const id = `command-${index}`;
      const tool = {
        ...command,
        id,
        input: `printf ${index}`,
        status: 'completed',
        output: session === 'reopened' && index === 0 ? 'inline output' : '',
        output_source: session === 'reopened' && index === 0 ? undefined : source(session, id),
      };
      return { id, turn, role: 'assistant' as const, text: '', tool };
    });
    return (
      <>
        <button onClick={() => setSession('reopened')}>Switch session</button>
        <Conversation key={session} messages={messages} turns={{}} onDiff={onDiff} report={report} />
      </>
    );
  }

  render(<Fixture />);
  const group = page.getByRole('button', { name: '24 commands' });
  await expect.element(group).toHaveAttribute('aria-expanded', 'false');
  expect(invoke).not.toHaveBeenCalled();
  await group.click();
  await expect.element(page.getByText('printf 23', { exact: true })).toBeVisible();
  expect(invoke).not.toHaveBeenCalled();

  invoke.mockRejectedValueOnce({ code: 'fixture', message: 'Archived output unavailable' });
  const second = page.getByRole('button', { name: 'View output' }).nth(1);
  await second.click();
  await expect.element(page.getByText('Archived output unavailable')).toBeVisible();
  expect(invoke.mock.calls).toEqual([request('original', 'command-1')]);

  invoke.mockResolvedValueOnce({ text: 'original second output', next_offset: null });
  await page.getByRole('button', { name: 'Retry loading output' }).click();
  await expect.element(page.getByText('original second output')).toBeVisible();
  expect(invoke.mock.calls).toEqual([request('original', 'command-1'), request('original', 'command-1')]);

  let finishLate!: (chunk: { text: string; next_offset: number }) => void;
  const late = new Promise<{ text: string; next_offset: number }>((resolve) => {
    finishLate = resolve;
  });
  invoke.mockReturnValueOnce(late);
  await page.getByRole('button', { name: 'View output' }).nth(1).click();
  await expect.element(page.getByText('Loading output…')).toBeVisible();
  await group.click();
  await expect.element(page.getByText('original second output')).not.toBeInTheDocument();

  await page.getByRole('button', { name: 'Switch session' }).click();
  const reopened = page.getByRole('button', { name: '2 commands' });
  await expect.element(reopened).toHaveAttribute('aria-expanded', 'false');
  expect(invoke.mock.calls).toHaveLength(3);
  invoke.mockResolvedValueOnce({ text: 'reopened second output', next_offset: null });
  await reopened.click();
  await expect.element(page.getByText('inline output')).toBeVisible();
  await expect.element(page.getByText('reopened second output')).toBeVisible();
  finishLate({ text: 'late original output', next_offset: 99 });
  await late;
  await expect.element(page.getByText('late original output')).not.toBeInTheDocument();
  expect(invoke.mock.calls).toEqual([
    request('original', 'command-1'),
    request('original', 'command-1'),
    request('original', 'command-2'),
    request('reopened', 'command-1'),
  ]);
  expect(report).not.toHaveBeenCalled();
});
