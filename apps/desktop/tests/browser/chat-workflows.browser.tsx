import { Tooltip } from 'radix-ui';
import { useCallback, useState } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { call, openLink } from '../../src/bridge/client';
import { emptyTiming, type SessionAction } from '../../src/bridge/session';
import type { SessionSnapshot, ToolItem } from '../../src/bridge/types';
import { Chat } from '../../src/chat/Chat';
import { Conversation } from '../../src/chat/Conversation';
import { ConversationLoading } from '../../src/chat/ConversationLoading';
import { Questions } from '../../src/chat/Questions';
import { initialChat, type ChatState, type ChatUpdate, type Message } from '../../src/chat/state';
import { ToolMessage } from '../../src/chat/ToolMessage';
import { render } from './render';
import '../../src/styles/chat.css';
import '../../src/styles/composer.css';
import '../../src/styles/controls.css';

vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: vi.fn(),
  openLink: vi.fn().mockResolvedValue(undefined),
}));
const invoke = vi.mocked(call);
const noop = async () => {};
let session = 0;
beforeEach(() => {
  invoke.mockReset();
  vi.mocked(openLink).mockClear();
});
afterEach(() => vi.restoreAllMocks());

function mountChat(overrides: Partial<ChatState> = {}) {
  const initial = {
    ...initialChat(
      {
        id: 'fixture-' + ++session,
        title: 'Fixture',
        cwd: '/project',
        created_at: 1,
        updated_at: 1,
        archived: false,
        state: 'idle',
      },
      'fixture',
      {
        mode: 'agent',
        model: 'fixture',
        effort: 'medium',
        full_access: false,
        approval_policy: 'on-request',
        reviewer: 'user',
      },
      [],
    ),
    ...overrides,
  };
  const snapshot: SessionSnapshot = {
    status: initial.status,
    goal: initial.goal,
    plan: initial.plan,
    settings: initial.settings,
    environment: initial.environment,
    turn: initial.turn,
    current_turn: null,
    pending: [],
    closed: initial.closed,
  };
  invoke.mockResolvedValue(snapshot);
  const action = vi.fn<(action: SessionAction) => Promise<void>>().mockResolvedValue(undefined);
  const history = vi.fn(noop);
  const freshPlan = vi.fn(noop);
  const resume = vi.fn();
  const report = vi.fn();
  function Fixture() {
    const [chat, setChat] = useState(initial);
    const update = useCallback<ChatUpdate>(
      (change) => setChat((previous) => (typeof change === 'function' ? change(previous) : { ...previous, ...change })),
      [],
    );
    return (
      <Tooltip.Provider>
        <Chat
          chat={chat}
          update={update}
          onAction={action}
          onResume={resume}
          onFreshPlan={freshPlan}
          onHistory={history}
          onRevert={noop}
          onReloadEdit={noop}
          onDiff={vi.fn()}
          report={report}
        />
      </Tooltip.Provider>
    );
  }
  render(<Fixture />);
  return { action, history, freshPlan, resume, report, initial };
}

const plan = { id: 'plan', role: 'assistant', plan: true, complete: true, text: '## Review fixture' } as const;

it('implements an active plan and routes the fresh-context choice separately', async () => {
  const { action, freshPlan, initial } = mountChat({ messages: [plan] });
  await page.getByRole('button', { name: 'Implement plan', exact: true }).click();
  await expect.poll(() => action.mock.calls.length).toBe(1);
  expect(action).toHaveBeenCalledExactlyOnceWith({ action: 'submit', text: 'Implement the plan.' });
  await page.getByRole('button', { name: 'Clear context and implement' }).click();
  expect(freshPlan).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ session: initial.session }), plan);
});

it('enters plan revision through the plan card and returns to the plan actions on cancel', async () => {
  const { action } = mountChat({ messages: [plan] });
  await page.getByRole('button', { name: 'Continue planning' }).click();
  await expect
    .element(page.getByRole('textbox', { name: 'Message Codex' }))
    .toHaveAttribute('placeholder', 'What would you like to change in the plan?');
  expect(action).toHaveBeenCalledExactlyOnceWith({ action: 'settings', settings: { mode: 'plan' } });
  await page.getByRole('button', { name: 'Cancel plan revision' }).click();
  await expect.element(page.getByRole('button', { name: 'Continue planning' })).toBeVisible();
});

it('lets a retryable history error and a closed session use their distinct recovery actions', async () => {
  const { history, resume } = mountChat({
    historyError: { message: 'Fixture history is unavailable', cursor: null },
    closed: true,
  });
  await page.getByRole('button', { name: 'Retry loading history' }).click();
  expect(history).toHaveBeenCalledOnce();
  await expect.element(page.getByRole('textbox', { name: 'Message Codex' })).not.toBeInTheDocument();
  await page.getByRole('button', { name: 'Resume session' }).click();
  expect(resume).toHaveBeenCalledOnce();
});

it('offers explicit recovery and preserves a replacement message after a recovery submission fails', async () => {
  const { action } = mountChat({
    environment: {
      status: 'action_required',
      code: 'RECOVERY_RETRIES_EXHAUSTED',
      message: 'Connection needs attention',
    },
  });
  await page.getByRole('button', { name: 'Retry', exact: true }).click();
  expect(action).toHaveBeenCalledWith({ action: 'retry' });
  action.mockRejectedValueOnce(new Error('Fixture is still offline'));
  const input = page.getByRole('textbox', { name: 'Message Codex' });
  await input.fill('Replace the message');
  await page.getByRole('button', { name: 'Send message' }).click();
  await expect.element(page.getByText('Fixture is still offline', { exact: true })).toBeVisible();
  await expect.element(input).toHaveValue('Replace the message');
});

it('confirms Full Access before requesting a change and applies auto-review separately', async () => {
  const { action } = mountChat();
  const permissions = page.getByRole('button', { name: 'Permissions', exact: true });
  const chooseFull = async () => {
    await permissions.click();
    await page.getByRole('button', { name: /^Full Access/ }).click();
  };
  await chooseFull();
  const dialog = page.getByRole('dialog', { name: 'Enable Full Access?' });
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  expect(action).not.toHaveBeenCalled();
  await chooseFull();
  await dialog.getByRole('button', { name: 'Enable Full Access' }).click();
  await expect.element(dialog).not.toBeInTheDocument();
  expect(action).toHaveBeenCalledExactlyOnceWith({ action: 'settings', settings: { permissions: 'full_access' } });
  await permissions.click();
  await page.getByRole('button', { name: /^Auto-review/ }).click();
  expect(action).toHaveBeenLastCalledWith({
    action: 'settings',
    settings: { permissions: 'workspace', reviewer: 'auto_review' },
  });
});

it('chooses a model and reasoning effort and trims a custom model ID', async () => {
  const { action } = mountChat({
    models: [
      {
        id: 'fixture',
        name: 'Primary fixture',
        description: 'Default',
        efforts: ['medium', 'high'],
        default_effort: 'medium',
      },
      {
        id: 'alternate',
        name: 'Alternate fixture',
        description: 'Different effort',
        efforts: ['low'],
        default_effort: 'low',
      },
    ],
  });
  const model = page.getByRole('button', { name: 'Model and reasoning' });
  await model.click();
  await page.getByRole('button', { name: /^Alternate fixture/ }).click();
  expect(action).toHaveBeenCalledWith({ action: 'settings', settings: { model: 'alternate', effort: 'low' } });
  await page.getByRole('button', { name: 'high', exact: true }).click();
  expect(action).toHaveBeenCalledWith({ action: 'settings', settings: { effort: 'high' } });
  await model.click();
  await page.getByRole('button', { name: 'Other model…' }).click();
  const custom = page.getByRole('textbox', { name: 'Custom model ID' });
  const use = page.getByRole('button', { name: 'Use model' });
  await custom.fill('  ');
  await expect.element(use).toBeDisabled();
  await custom.fill('  custom-fixture  ');
  await use.click();
  expect(action).toHaveBeenLastCalledWith({ action: 'settings', settings: { model: 'custom-fixture' } });
});

it('opens session status, copies the fixture ID, and refreshes the mocked usage', async () => {
  const copy = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue(undefined);
  const { initial } = mountChat();
  await page.getByRole('button', { name: 'Session status (/status)' }).click();
  const dialog = page.getByRole('dialog', { name: 'Session status' });
  await dialog.getByRole('button', { name: 'Copy session ID' }).click();
  expect(copy).toHaveBeenCalledExactlyOnceWith(initial.session.id);
  await dialog.getByRole('button', { name: 'Refresh session status' }).click();
  expect(invoke).toHaveBeenCalledWith('session_status', { id: initial.session.id });
  await dialog.getByRole('button', { name: 'Close' }).click();
  await expect.element(dialog).not.toBeInTheDocument();
});

it('copies a completed response using a mocked clipboard and opens the message editor from its row', async () => {
  const copy = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue(undefined);
  mountChat({
    turns: { turn: { id: 'turn', status: 'completed', timing: emptyTiming() } },
    messages: [
      { id: 'question', role: 'user', text: 'Fixture prompt', turn: 'turn', canEdit: true },
      { id: 'answer', role: 'assistant', text: 'Fixture answer', turn: 'turn', phase: 'final_answer' },
    ],
  });
  await page.getByRole('button', { name: 'Copy response' }).click();
  expect(copy).toHaveBeenCalledExactlyOnceWith('Fixture answer');
  await page.getByRole('button', { name: 'Edit message', exact: true }).click();
  await expect.element(page.getByRole('textbox', { name: 'Edit message' })).toHaveValue('Fixture prompt');
});

it('shows failed conversation-opening actions without opening another window', async () => {
  const retry = vi.fn();
  const back = vi.fn();
  render(
    <ConversationLoading
      opening={{
        id: 'fixture',
        target: { server: 'fixture', path: '/project' },
        title: 'Fixture',
        phase: 'failed',
        error: 'Fixture cannot open',
      }}
      onRetry={retry}
      onTrustAndRetry={vi.fn()}
      onBack={back}
    />,
  );
  await expect.element(page.getByRole('alert').getByText('Fixture cannot open', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Retry' }).click();
  await page.getByRole('button', { name: 'Back' }).click();
  expect(retry).toHaveBeenCalledOnce();
  expect(back).toHaveBeenCalledOnce();
});

it('loads tool output only on expansion and retries an unsuccessful paginated read', async () => {
  const tool: ToolItem = {
    id: 'tool',
    kind: 'commandExecution',
    title: 'Fixture operation',
    input: 'fixture action',
    output: '',
    status: 'completed',
    changes: [],
    output_source: { session: 'session', turn: 'turn', item: 'tool', cursor: null },
  };
  invoke
    .mockRejectedValueOnce(new Error('Fixture output unavailable'))
    .mockResolvedValueOnce({ text: 'First output · ', next_offset: 15 })
    .mockResolvedValueOnce({ text: 'second chunk', next_offset: null });
  render(<ToolMessage tool={tool} report={vi.fn()} onDiff={vi.fn()} />);
  const heading = page.getByRole('button', { name: /^Fixture operation/ });
  await expect.element(heading).toHaveAttribute('aria-expanded', 'false');
  expect(invoke).not.toHaveBeenCalled();
  await heading.click();
  await expect.element(page.getByRole('alert')).toHaveTextContent('Fixture output unavailable');
  await page.getByRole('button', { name: 'Retry loading output' }).click();
  await expect.element(page.getByText('First output · second chunk', { exact: true })).toBeVisible();
  expect(invoke.mock.calls.map(([, args]) => (args as { offset: number }).offset)).toEqual([0, 0, 15]);
  await heading.click();
  await expect.element(page.getByRole('region', { name: 'Tool output' })).not.toBeInTheDocument();
});

it('shows file changes directly in the conversation and routes them to the sidebar action', async () => {
  const diff = { path: 'fixture.rs', diff: '@@ -1 +1 @@\n-before\n+after\n' };
  const select = vi.fn();
  render(
    <ToolMessage
      tool={{
        id: 'fixture-tool',
        kind: 'fileChange',
        title: 'Fixture result',
        input: 'Changed text',
        output: 'Tool output fixture',
        changes: [diff],
        status: 'completed',
        links: [{ title: 'Fixture reference', url: 'https://example.invalid/reference' }],
      }}
      report={vi.fn()}
      onDiff={select}
    />,
  );
  const tool = page.getByRole('button', { name: /^Fixture result/ });
  const file = page.getByRole('button', { name: 'fixture.rs' });
  await expect.element(file).toBeVisible();
  await file.click();
  expect(select.mock.calls).toEqual([[diff]]);
  await file.click({ button: 'right' });
  await expect.element(page.getByRole('menuitem', { name: 'Open in New Window' })).not.toBeInTheDocument();
  await page.getByRole('menuitem', { name: 'View changes' }).click();
  expect(select.mock.calls).toEqual([[diff], [diff]]);
  await tool.click();
  await page.getByRole('link', { name: 'Fixture reference' }).click();
  expect(openLink).toHaveBeenCalledExactlyOnceWith('https://example.invalid/reference');
  await tool.click();
  await expect.element(file).toBeVisible();
});

it('opens the mocked MCP authorization URL and submits the user acknowledgement', async () => {
  const action = vi.fn().mockResolvedValue(undefined);
  const url = 'https://example.invalid/auth';
  render(
    <Questions
      questions={[
        { id: 'mcp-auth', interaction: { kind: 'mcp_url', server: 'fixture', message: 'Authorize fixture', url } },
      ]}
      onAction={action}
    />,
  );
  await page.getByRole('button', { name: 'Open authorization page' }).click();
  expect(openLink).toHaveBeenCalledExactlyOnceWith(url);
  await page.getByRole('button', { name: 'Continue' }).click();
  expect(action).toHaveBeenCalledExactlyOnceWith({
    action: 'interact',
    request: 'mcp-auth',
    answer: { action: 'accept', values: {} },
  });
});

it('keeps mixed work compact and preserves disclosure through live updates and restored history', async () => {
  const turn = 'mixed';
  const change = { path: 'src/main.rs', diff: 'Latest edit' };
  const archived = { session: 'session', turn, item: 'command', cursor: null };
  const step = (id: string, kind: string, fields: Partial<ToolItem> = {}): Message => ({
    id,
    turn,
    role: 'assistant',
    text: '',
    tool: { id, kind, title: id, status: 'completed', output: '', changes: [], ...fields },
  });
  const initial = [
    step('command', 'commandExecution', { title: 'printf hello', output_source: archived }),
    step('reasoning', 'reasoning', {
      title: 'Reasoning summary',
      output_source: { ...archived, item: 'reasoning' },
    }),
    step('mcp', 'mcpToolCall', { title: 'docs · search', status: 'inProgress' }),
    step('edit', 'fileChange', { changes: [change] }),
    step('reviewer', 'subAgentActivity', {
      title: 'Subagent · /root/reviewer',
      input: 'Review the fixture',
      status: 'started',
    }),
  ];
  const read = step('read', 'commandExecution', { read_files: [{ name: 'main.rs', path: '/project/src/main.rs' }] });
  const onDiff = vi.fn();
  const onOpenFile = vi.fn(noop);
  invoke.mockResolvedValue({ text: 'Command result', next_offset: null });

  function Fixture() {
    const [messages, setMessages] = useState(initial);
    return (
      <>
        <button onClick={() => setMessages([read, ...messages])}>Prepend history</button>
        <button
          onClick={() =>
            setMessages([
              ...messages.map((message) =>
                message.id === 'mcp'
                  ? step('mcp', 'mcpToolCall', { title: 'docs · search', status: 'failed' })
                  : message,
              ),
              step('next', 'dynamicToolCall', { title: 'fixture · next' }),
            ])
          }
        >
          Append step
        </button>
        <Conversation
          messages={messages}
          turns={{}}
          activeTurn={turn}
          mcpProgress={new Map([['mcp', 'Searching documents']])}
          onDiff={onDiff}
          onOpenFile={onOpenFile}
          report={vi.fn()}
        />
      </>
    );
  }
  render(<Fixture />);
  const group = page.getByRole('button', { name: /^1 command.*1 tool call.*Running/ });
  await expect.element(group).toHaveAttribute('aria-expanded', 'false');
  await expect.element(group).toHaveAccessibleDescription('Running docs · search');
  await expect.element(page.getByRole('status')).toHaveTextContent('Searching documents');
  await page.getByRole('button', { name: change.path }).click();
  expect(onDiff).toHaveBeenCalledExactlyOnceWith(change);
  expect(invoke).not.toHaveBeenCalled();

  await group.click();
  await page.getByRole('button', { name: 'Prepend history' }).click();
  await expect.element(group).toHaveAttribute('aria-expanded', 'true');
  await page.getByRole('link', { name: '/project/src/main.rs' }).click();
  expect(onOpenFile).toHaveBeenCalledExactlyOnceWith('/project/src/main.rs');
  const items = document.querySelectorAll('.command-group-items [data-tool-id]');
  expect([...items].map((item) => item.getAttribute('data-tool-id'))).toEqual([
    'read',
    'command',
    'reasoning',
    'mcp',
    'edit',
    'reviewer',
  ]);
  expect([...items].every((item) => item.getAttribute('data-tool-id') === item.getAttribute('data-message-id'))).toBe(
    true,
  );
  expect(invoke).not.toHaveBeenCalled();
  await page.getByRole('button', { name: 'View output' }).click();
  await expect.element(page.getByText('Command result', { exact: true })).toBeVisible();
  expect(invoke).toHaveBeenCalledExactlyOnceWith('session_tool_output', { id: 'session', source: archived, offset: 0 });

  await group.click();
  await page.getByRole('button', { name: 'Append step' }).click();
  const failed = page.getByRole('button', { name: /^1 command.*1 file read.*2 tool calls.*Failed/ });
  await expect.element(failed).toHaveAttribute('aria-expanded', 'false');
  await expect.element(failed).toHaveAccessibleDescription('Failed docs · search');
  await expect.element(page.getByText('Searching documents', { exact: true })).not.toBeInTheDocument();
  await expect.element(page.getByRole('button', { name: change.path })).toBeVisible();
  await expect.element(page.getByText('Command result', { exact: true })).not.toBeInTheDocument();
});
