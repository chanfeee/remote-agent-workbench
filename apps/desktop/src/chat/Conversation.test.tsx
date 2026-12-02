import { Tooltip } from 'radix-ui';
import { renderToStaticMarkup } from 'react-dom/server';
import { expect, it } from 'vitest';
import { emptyTiming, type TurnState } from '../bridge/session';
import type { ToolItem } from '../bridge/types';
import { Conversation } from './Conversation';
import type { Message } from './state';

it('keeps empty stopped turns before new progress, including history loaded after the active turn', () => {
  const earlier: TurnState = {
    id: '01a09170-0000-7000-8000-000000000000',
    status: 'interrupted',
    timing: emptyTiming(),
  };
  const stopped: TurnState = {
    id: '01a09171-be5e-7ef3-aa04-8fc1458a0adf',
    status: 'interrupted',
    timing: { started_at: 1789146545, completed_at: 1789146718, duration_ms: 172185 },
  };
  const active: TurnState = {
    id: '01a09174-ab4d-7422-ae6e-174e6947cef7',
    status: 'inProgress',
    timing: { ...emptyTiming(), started_at: 1789146737 },
  };
  const render = (messages: Message[]) =>
    renderToStaticMarkup(
      <Tooltip.Provider>
        <Conversation
          turns={{ [active.id]: active, [stopped.id]: stopped, [earlier.id]: earlier }}
          messages={messages}
          onDiff={() => {}}
          report={() => {}}
        />
      </Tooltip.Provider>,
    );
  const order = (html: string) => [...html.matchAll(/data-turn-id="([^"]+)"/g)].map((match) => match[1]);
  expect(order(render([]))).toEqual([earlier.id, stopped.id, active.id]);

  const progress: Message = { id: 'progress', turn: active.id, role: 'assistant', text: 'Current progress' };
  const pending: Message = { id: 'pending', role: 'user', text: 'Pending follow-up' };
  const html = render([progress, pending]);
  expect(order(html)).toEqual([earlier.id, stopped.id, active.id]);
  expect(html).toContain('Worked for 2m 52s');
  expect(html.lastIndexOf('· Stopped')).toBeLessThan(html.indexOf('Current progress'));
  expect(html.indexOf('Current progress')).toBeLessThan(html.indexOf('Pending follow-up'));

  // Late output still belongs to its original turn, even after new progress arrives.
  const updated = render([
    { ...progress, text: 'Current progress continues' },
    pending,
    { id: 'late', turn: stopped.id, role: 'assistant', text: 'Earlier output' },
  ]);
  expect(order(updated)).toEqual([earlier.id, stopped.id, active.id]);
  expect(updated.indexOf('Earlier output')).toBeLessThan(updated.lastIndexOf('· Stopped'));
  expect(updated.lastIndexOf('· Stopped')).toBeLessThan(updated.indexOf('Current progress continues'));
});

it('joins earlier replies to their questions and gives only the first user in each turn editability', () => {
  const messages: Message[] = [
    { id: 'reply', turn: 'a', role: 'user', clientId: 'question:question', text: 'Pick a color\nBlue' },
    { id: 'after-reply', turn: 'a', role: 'user', text: 'This user follows the hidden reply' },
    {
      id: 'question',
      turn: 'a',
      role: 'assistant',
      delivery: 'async',
      text: '',
      questions: [{ title: 'Pick a color', options: ['Blue', 'Green'] }],
    },
    { id: 'first', turn: 'b', role: 'user', text: 'First visible user' },
    { id: 'second', turn: 'b', role: 'user', text: 'Second visible user' },
    { id: 'locked', turn: 'c', role: 'user', text: 'Locked user', canEdit: false },
    { id: 'after-locked', turn: 'c', role: 'user', text: 'User after locked user' },
  ];
  const html = renderToStaticMarkup(
    <Conversation messages={messages} turns={{}} onEdit={() => {}} onDiff={() => {}} report={() => {}} />,
  );
  expect(html.match(/aria-label="Question results"/g)).toHaveLength(1);
  expect(html).toContain('<dd>Blue</dd>');
  const editableIds = [...html.matchAll(/<article data-message-id="([^"]+)"[^>]*>((?:(?!<\/article>)[\s\S])*)/g)]
    .filter(([, , body]) => body.includes('aria-label="Edit message"'))
    .map(([, id]) => id);
  expect(editableIds).toEqual(['first']);
});

it('folds restored tool activity by visible order and keeps legacy and current turn boundaries', () => {
  const command = (id: string, turn?: string): Message => ({
    id,
    turn,
    role: 'assistant',
    text: '',
    tool: {
      id,
      kind: 'commandExecution',
      status: 'completed',
      title: `printf ${id}`,
      output: `output-${id}`,
      changes: [],
    },
  });
  const repeated = command('older-2', 'a');
  const messages: Message[] = [
    command('legacy-1'),
    command('legacy-2'),
    { id: 'legacy-reply', role: 'assistant', text: 'Legacy reply' },
    command('legacy-3'),
    command('older-1', 'a'),
    repeated,
    repeated,
    { id: 'reply', turn: 'a', role: 'assistant', text: 'Reply between commands' },
    command('older-3', 'a'),
    command('newer-1', 'b'),
    command('legacy-4'),
    { id: 'user', role: 'user', text: '/review' },
    command('legacy-5'),
  ];
  const html = renderToStaticMarkup(
    <Conversation messages={messages} turns={{}} onDiff={() => {}} report={() => {}} />,
  );
  const groups = [...html.matchAll(/class="tool-title" title="([^"]+)"/g)].map((match) => match[1]);
  expect(groups).toEqual(['2 commands', '1 command', '1 command', '2 commands', '1 command', '1 command', '1 command']);
  expect(html.match(/aria-expanded="false"/g)).toHaveLength(groups.length);
  expect(html).toContain('Reply between commands');
  expect(html).toContain('Legacy reply');
  expect(html).toContain('/review');
  expect(html).not.toContain('printf');
  expect(html).not.toContain('output-');
});

it('folds mixed work above the final answer and surfaces the failed step and latest diff while collapsed', () => {
  const turn: TurnState = { id: 'turn', status: 'completed', timing: emptyTiming() };
  const work = (id: string, kind: string, fields: Partial<ToolItem> = {}): Message => ({
    id,
    turn: turn.id,
    role: 'assistant',
    text: '',
    tool: {
      id,
      kind,
      title: id,
      status: 'completed',
      output: 'Details hidden while collapsed',
      changes: [],
      ...fields,
    },
  });
  const html = renderToStaticMarkup(
    <Tooltip.Provider>
      <Conversation
        messages={[
          work('command', 'commandExecution', { changes: [{ path: 'main.rs', diff: 'Earlier diff' }] }),
          work('read', 'mcpToolCall', { title: 'raw_agent_workspace · read_workspace_file' }),
          work('reasoning', 'reasoning'),
          work('mcp', 'mcpToolCall', { title: 'docs · search', status: 'failed' }),
          work('edit', 'fileChange', { changes: [{ path: 'main.rs', diff: 'Latest diff' }] }),
          work('subagent', 'collabAgentToolCall', { title: 'Ask reviewer', status: 'inProgress' }),
          {
            id: 'answer',
            turn: turn.id,
            role: 'assistant',
            phase: 'final_answer',
            text: '**Final conclusion**',
            complete: true,
          },
        ]}
        turns={{ [turn.id]: turn }}
        onDiff={() => {}}
        report={() => {}}
      />
    </Tooltip.Provider>,
  );

  expect(html.match(/class="tool command-group"/g)).toHaveLength(1);
  expect(html).toContain('1 command · 1 file read · 1 edit · 1 tool call · 1 subagent step · 1 reasoning step');
  expect(html).toContain('title="docs · search"');
  expect(html).toContain('aria-expanded="false"');
  expect(html).not.toContain('data-tool-id');
  expect(html).not.toContain('Details hidden while collapsed');
  expect(html).not.toContain('Ask reviewer');
  expect(html).toContain('data-settled="true"');
  expect(html.match(/class="diff-link"/g)).toHaveLength(1);
  expect(html).toContain('<span>main.rs</span>');
  expect(html).toContain('<strong>Final conclusion</strong>');
  expect(html.indexOf('main.rs')).toBeLessThan(html.indexOf('Final conclusion'));
});

it('keeps a pending async prompt visible between activity cards', () => {
  const step = (id: string): Message => ({
    id,
    turn: 'turn',
    role: 'assistant',
    text: '',
    tool: { id, kind: 'reasoning', title: 'Reasoning summary', status: 'completed', output: '', changes: [] },
  });
  const html = renderToStaticMarkup(
    <Conversation
      messages={[
        step('first'),
        {
          ...step('prompt'),
          delivery: 'async',
          questions: [{ title: 'Choose a scope', options: ['All files'] }],
        },
        step('last'),
      ]}
      turns={{}}
      onAnswer={async () => {}}
      onDiff={() => {}}
      report={() => {}}
    />,
  );
  expect(html.match(/class="tool command-group"/g)).toHaveLength(2);
  expect(html).toContain('Your input is needed');
  expect(html).toContain('Choose a scope');
});
