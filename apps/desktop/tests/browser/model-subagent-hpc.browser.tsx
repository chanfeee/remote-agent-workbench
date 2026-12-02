import { useState } from 'react';
import { beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import type { SessionAction } from '../../src/bridge/session';
import { defaultAppPreferences } from '../../src/bridge/preferences';
import type { ConfigReport, ToolItem } from '../../src/bridge/types';
import { Conversation } from '../../src/chat/Conversation';
import { SettingsMenu, type SettingsMenuName } from '../../src/chat/composer/SettingsMenu';
import type { ComposerState } from '../../src/chat/composer/model';
import { Questions } from '../../src/chat/Questions';
import { ToolMessage } from '../../src/chat/ToolMessage';
import { ServerDialog } from '../../src/settings/ServerDialog';
import { acceptPreferences } from '../../src/settings/preferences';
import { server } from './fixtures';
import { render } from './render';

vi.mock(import('../../src/bridge/client'), async (original) => ({ ...(await original()), call: vi.fn() }));
const invoke = vi.mocked(call);
let revision = 0;

beforeEach(() => {
  invoke.mockReset();
  acceptPreferences({ ...defaultAppPreferences, language: 'en', revision: ++revision });
});

function mountSettingsMenu() {
  const action = vi.fn<(action: SessionAction) => void>();
  function Fixture() {
    const [menu, setMenu] = useState<SettingsMenuName | null>(null);
    const [settings, setSettings] = useState<ComposerState['settings']>({
      mode: 'agent',
      model: 'fixture-model',
      effort: 'medium',
      full_access: false,
      approval_policy: 'on-request',
      reviewer: 'user',
      service_tier: null,
      summary: 'auto',
    });
    return (
      <SettingsMenu
        chat={{
          server: server.name,
          draft: '',
          composerMode: 'code',
          goal: null,
          turn: null,
          ready: true,
          models: [
            {
              id: 'fixture-model',
              name: 'Fixture model',
              description: '',
              efforts: ['medium'],
              default_effort: 'medium',
              default_service_tier: 'standard',
              service_tiers: [
                { id: 'fast-tier-from-native', name: 'Fast', description: 'Faster responses' },
                { id: 'standard', name: 'Standard', description: 'Default speed' },
              ],
            },
          ],
          settings,
        }}
        disabled={false}
        menu={menu}
        setMenu={setMenu}
        setMode={vi.fn().mockResolvedValue(undefined)}
        perform={async (request) => {
          action(request);
          if (request.action === 'settings') setSettings((previous) => ({ ...previous, ...request.settings }));
        }}
      />
    );
  }
  render(<Fixture />);
  return { action, model: page.getByRole('button', { name: 'Model and reasoning' }) };
}

it('dispatches exact settings actions to enable and disable Fast mode', async () => {
  const { action, model } = mountSettingsMenu();
  const fast = page.getByRole('button', { name: 'Fast', exact: true });
  await model.click();
  await expect.element(fast).toHaveAttribute('aria-pressed', 'false');
  await fast.click();
  await expect.element(model).toMatchTextContent(/· Fast$/);

  await model.click();
  await expect.element(fast).toHaveAttribute('aria-pressed', 'true');
  await fast.click();
  await expect.element(model).not.toMatchTextContent(/· Fast$/);
  expect(action.mock.calls).toEqual([
    [{ action: 'settings', settings: { service_tier: 'fast-tier-from-native' } }],
    [{ action: 'settings', settings: { service_tier: null } }],
  ]);
});

it('dispatches each reasoning summary choice and displays the acknowledged selection', async () => {
  const { action, model } = mountSettingsMenu();
  const summaries = page.getByRole('group', { name: 'Reasoning summary' });
  await model.click();
  for (const summary of ['concise', 'detailed', 'none']) {
    const option = summaries.getByRole('button', { name: summary, exact: true });
    await option.click();
    await expect.element(summaries).not.toBeInTheDocument();
    await model.click();
    await expect.element(option).toHaveAttribute('aria-pressed', 'true');
  }
  expect(action.mock.calls).toEqual([
    [{ action: 'settings', settings: { summary: 'concise' } }],
    [{ action: 'settings', settings: { summary: 'detailed' } }],
    [{ action: 'settings', settings: { summary: 'none' } }],
  ]);
});

it('renders the subagent icon, title, status and expandable tool details', async () => {
  render(
    <ToolMessage
      tool={{
        id: 'subagent-tool',
        kind: 'collabAgentToolCall',
        title: 'collabAgentToolCall',
        status: 'completed',
        input: 'Review the fixture',
        output: 'Review complete',
        changes: [],
      }}
      onDiff={vi.fn()}
      report={vi.fn()}
    />,
  );
  const heading = page.getByRole('button', { name: 'Subagent Done' });
  await expect.element(heading).toHaveAttribute('aria-expanded', 'false');
  expect(heading.element().querySelector('svg.lucide-bot[aria-hidden="true"]')).not.toBeNull();
  const input = page.getByText('Review the fixture', { exact: true });
  const output = page.getByRole('region', { name: 'Tool output' });
  await expect.element(input).not.toBeInTheDocument();
  await heading.click();
  await expect.element(heading).toHaveAttribute('aria-expanded', 'true');
  await expect.element(input).toBeVisible();
  await expect.element(output.getByText('Review complete', { exact: true })).toBeVisible();
});

it('keeps collaboration activity, wait feedback and child results distinct in both languages', async () => {
  const source = { session: 'parent', turn: 'root', item: 'opaque-native-completion', cursor: null };
  invoke.mockResolvedValueOnce({ text: 'Child-only summary', next_offset: null });
  invoke.mockResolvedValueOnce({ text: '', next_offset: null });
  const tool = (item: Partial<ToolItem>): ToolItem => ({
    id: 'start',
    kind: 'subAgentActivity',
    title: 'Subagent · /root/reviewer',
    status: 'started',
    output: '',
    changes: [],
    ...item,
  });
  const items = [
    tool({}),
    tool({ id: 'done', status: 'completed', output_source: source }),
    tool({
      id: 'unmatched',
      title: 'Subagent · /root/helper',
      status: 'completed',
      output_source: { ...source, item: 'unmatched-native-completion' },
    }),
    tool({
      id: 'wait',
      kind: 'subagentWait',
      title: 'Wait for subagents',
      status: 'completed',
      output: 'This wait returned without an attached result.',
    }),
  ];
  render(
    <Conversation
      messages={items.map((tool) => ({ id: tool.id, role: 'assistant', turn: 'root', text: '', tool }))}
      turns={{}}
      onDiff={vi.fn()}
      report={vi.fn()}
    />,
  );

  const activity = page.getByRole('button', { name: '4 subagent steps' });
  await expect.element(activity).toHaveAttribute('aria-expanded', 'false');
  await activity.click();
  await expect.element(page.getByText('Started', { exact: true })).toBeVisible();
  await expect.element(page.getByRole('button', { name: 'Wait for subagents Wait ended' })).toBeVisible();
  expect(invoke).not.toHaveBeenCalled();
  await page.getByRole('button', { name: 'Subagent · /root/reviewer Done' }).click();
  expect(invoke).not.toHaveBeenCalled();
  await page.getByRole('button', { name: 'View output' }).click();
  await expect.element(page.getByText('Child-only summary')).toBeVisible();
  expect(invoke).toHaveBeenCalledExactlyOnceWith('session_tool_output', { id: 'parent', source, offset: 0 });

  acceptPreferences({ ...defaultAppPreferences, language: 'zh-CN', revision: ++revision });
  await expect.element(page.getByRole('button', { name: '4 个子代理步骤' })).toHaveAttribute('aria-expanded', 'true');
  await expect.element(page.getByRole('button', { name: '子代理 · /root/reviewer 已完成' })).toBeVisible();
  const wait = page.getByRole('button', { name: '等待子代理 等待已结束' });
  await wait.click();
  await expect.element(page.getByText('本次等待返回时未附带结果。', { exact: true })).toBeVisible();
  await expect.element(page.getByText('Child-only summary')).toBeVisible();
  await page.getByRole('button', { name: '子代理 · /root/helper 已完成' }).click();
  await page.getByRole('button', { name: '查看输出' }).click();
  await expect.element(page.getByText('这条活动暂无可查看的子代理结果。')).toBeVisible();
});

it('shows the Subagent badge only on subagent questions', async () => {
  render(
    <Questions
      questions={[
        { id: 'child', description: 'Subagent fixture request', subagent: true, threadId: 'child-thread' },
        { id: 'parent', description: 'Main fixture request', subagent: false },
      ]}
      onAction={vi.fn().mockResolvedValue(undefined)}
    />,
  );
  const badge = page.getByText('Subagent', { exact: true });
  const parent = page.getByText('Main fixture request', { exact: true });
  await expect.element(badge).toHaveAttribute('title', 'child-thread');
  expect(badge.element().closest('form')).toMatchTextContent('Subagent fixture request');
  await expect.element(parent).toBeVisible();
  expect(parent.element().closest('form')).not.toMatchTextContent('Subagent');
});

it('saves the selected execution mode and omits the HPC environment controls when adding a server', async () => {
  invoke.mockResolvedValue(undefined);
  const saved = vi.fn();
  render(<ServerDialog server={null} onClose={vi.fn()} onSaved={saved} />);
  await page.getByRole('textbox', { name: 'Name', exact: true }).fill('Fixture HPC');
  await page.getByRole('textbox', { name: /^SSH address/ }).fill('tester@fixture.invalid');
  await expect.element(page.getByRole('combobox', { name: 'Remote environment preset' })).not.toBeInTheDocument();
  await expect.element(page.getByRole('textbox', { name: /^Environment passthrough/ })).not.toBeInTheDocument();
  const mode = page.getByRole('combobox', { name: /^Default execution mode/ });
  await mode.selectOptions('Full Access');
  await page.getByRole('button', { name: 'Add server' }).click();
  expect(saved).toHaveBeenCalledOnce();
  expect(invoke).toHaveBeenCalledExactlyOnceWith('server_save', {
    operationId: expect.any(String),
    input: {
      name: 'Fixture HPC',
      address: 'tester@fixture.invalid',
      port: null,
      settings: [
        ['proxy.mode', 'direct'],
        ['background', 'true'],
        ['reconnect.max_attempts', '10'],
        ['execution.mode', 'unrestricted'],
      ],
    },
  });
});

it('leaves saved HPC settings intact when switching to Sandboxed mode', async () => {
  const config: ConfigReport = {
    saved_revision: 7,
    applied_revision: 7,
    items: [
      { key: 'execution.mode', value: 'unrestricted', application_state: 'applied' },
      { key: 'execution.env_preset', value: 'hpc', application_state: 'applied' },
      { key: 'execution.env_passthrough', value: 'FIXTURE_VAR, FIXTURE_*', application_state: 'applied' },
    ],
  };
  invoke.mockImplementation(async (command) => {
    if (command === 'server_config') return config;
    if (command === 'server_authentication') return { password_saved: false };
    throw new Error(`Unexpected command: ${command}`);
  });
  const saved = vi.fn();
  render(<ServerDialog server={server} onClose={vi.fn()} onSaved={saved} />);
  await expect.element(page.getByRole('combobox', { name: 'Remote environment preset' })).not.toBeInTheDocument();
  await expect.element(page.getByRole('textbox', { name: /^Environment passthrough/ })).not.toBeInTheDocument();
  const mode = page.getByRole('combobox', { name: /^Default execution mode/ });
  await expect.element(mode).toHaveValue('unrestricted');
  await mode.selectOptions('Sandboxed');
  await page.getByRole('button', { name: 'Save settings' }).click();
  await expect.poll(() => saved.mock.calls.length).toBe(1);
  expect(invoke).toHaveBeenLastCalledWith('server_config', {
    name: server.name,
    updates: [['execution.mode', 'sandboxed']],
    revision: 7,
  });
  expect(invoke.mock.calls.map(([command]) => command)).not.toContain('server_update');
});
