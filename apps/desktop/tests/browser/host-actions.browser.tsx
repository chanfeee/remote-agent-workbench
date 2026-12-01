import { useEffect, useState } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import type { HostAction, HostCatalog, HostCommandName, HostResult } from '../../src/bridge/composerHost';
import { useHostActions } from '../../src/app/HostActions';
import { render } from './render';

vi.mock(import('../../src/bridge/client'), async (original) => ({ ...(await original()), call: vi.fn() }));
const invoke = vi.mocked(call);
const firstCatalog: HostCatalog = {
  commands: ['chat', 'local', 'cloud', 'cloud-environment', 'pet'],
  environments: [
    { id: 'env-one', name: 'Fixture cloud' },
    { id: 'env-alt', name: 'Alternate fixture cloud' },
  ],
  projects: [{ id: 'project-one', name: 'Fixture local project' }],
};
const secondCatalog: HostCatalog = {
  ...firstCatalog,
  environments: [{ id: 'env-two', name: 'Other fixture cloud' }],
};

beforeEach(() => {
  invoke.mockReset();
  invoke.mockImplementation(async (command, args) => {
    const payload = args as { sessionId?: string; request?: HostAction } | undefined;
    if (command === 'host_catalog') {
      return (payload?.sessionId === 'session-two' ? secondCatalog : firstCatalog) as never;
    }
    if (command === 'host_action') {
      const request = payload?.request;
      let result: HostResult = {};
      if (request?.action === 'open') {
        result = { chat: `handle-${payload?.sessionId ?? 'none'}`, text: `Hello from ${request.mode}` };
      } else if (request?.action === 'send') {
        result = { text: `Reply: ${request.text}` };
      } else if (request?.action === 'pet') {
        result = { awake: true };
      }
      return result as never;
    }
    return undefined as never;
  });
});
afterEach(() => vi.restoreAllMocks());

function Harness() {
  const [sessionId, setSessionId] = useState<string | null>('session-one');
  const host = useHostActions(sessionId, 'workspace-context', () => {});
  useEffect(() => {
    const changeScope = () => setSessionId('session-two');
    window.addEventListener('fixture-change-host-scope', changeScope);
    return () => window.removeEventListener('fixture-change-host-scope', changeScope);
  }, []);
  return (
    <>
      <div aria-label="Host commands">
        {host.commands.map((command) => (
          <button key={command.name} type="button" onClick={() => void host.run(command.name, '')}>
            {command.name}
          </button>
        ))}
      </div>
      {host.dialog}
    </>
  );
}

const command = (name: HostCommandName) => page.getByRole('button', { name, exact: true });

it('selects a cloud environment without opening, then uses it for a functional chat', async () => {
  render(<Harness />);
  await expect.element(command('cloud-environment')).toBeVisible();
  await command('cloud-environment').click();
  await expect.element(page.getByRole('dialog', { name: 'Choose a cloud environment' })).toBeVisible();
  await page.getByLabelText('Fixture cloud').click();
  await page.getByRole('button', { name: 'Use environment' }).click();

  expect(invoke).not.toHaveBeenCalledWith(
    'host_action',
    expect.objectContaining({ request: { action: 'open', mode: 'cloud', target: 'env-one' } }),
  );
  await expect
    .element(page.getByRole('status').filter({ hasText: 'Selected cloud environment: Fixture cloud' }))
    .toBeVisible();

  await command('cloud').click();
  await expect.element(page.getByText('Hello from cloud')).toBeVisible();
  expect(invoke).toHaveBeenCalledWith('host_action', {
    sessionId: 'session-one',
    context: 'workspace-context',
    request: { action: 'open', mode: 'cloud', target: 'env-one' },
  });

  const input = page.getByRole('textbox', { name: 'Message host' });
  await input.fill('status please');
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  await expect.element(page.getByText('Reply: status please')).toBeVisible();
  await expect.element(input).toHaveValue('');
  expect(invoke).toHaveBeenCalledWith('host_action', {
    sessionId: 'session-one',
    context: 'workspace-context',
    request: { action: 'send', chat: 'handle-session-one', text: 'status please' },
  });
  await page.getByRole('button', { name: 'Close chat' }).click();
  expect(invoke).toHaveBeenCalledWith('host_action', {
    sessionId: 'session-one',
    context: 'workspace-context',
    request: { action: 'close', chat: 'handle-session-one' },
  });
});

it('cancels selectors without host actions and requires local project selection', async () => {
  render(<Harness />);
  await command('cloud-environment').click();
  await page.getByRole('button', { name: 'Cancel' }).click();
  expect(invoke).not.toHaveBeenCalledWith('host_action', expect.anything());

  await command('local').click();
  const project = page.getByLabelText('Fixture local project');
  await expect.element(project).toBeChecked();
  await expect.element(page.getByRole('dialog', { name: 'Choose a local project' })).toBeVisible();
  await page.getByRole('button', { name: 'Open local chat' }).click();
  expect(invoke).toHaveBeenCalledWith('host_action', {
    sessionId: 'session-one',
    context: 'workspace-context',
    request: { action: 'open', mode: 'local', target: 'project-one' },
  });
});

it('keeps the last confirmed cloud environment when a later selection is cancelled', async () => {
  render(<Harness />);
  await command('cloud-environment').click();
  await page.getByLabelText('Fixture cloud').click();
  await page.getByRole('button', { name: 'Use environment' }).click();

  await command('cloud-environment').click();
  await page.getByLabelText('Alternate fixture cloud').click();
  await page.getByRole('button', { name: 'Cancel' }).click();

  await command('cloud').click();
  await expect.element(page.getByText('Hello from cloud')).toBeVisible();
  expect(invoke).toHaveBeenCalledWith('host_action', {
    sessionId: 'session-one',
    context: 'workspace-context',
    request: { action: 'open', mode: 'cloud', target: 'env-one' },
  });
  expect(invoke).not.toHaveBeenCalledWith(
    'host_action',
    expect.objectContaining({ request: { action: 'open', mode: 'cloud', target: 'env-alt' } }),
  );
});

it('closes the old chat with its captured scope and clears selection when the chat scope changes', async () => {
  render(<Harness />);
  await command('cloud-environment').click();
  await page.getByLabelText('Fixture cloud').click();
  await page.getByRole('button', { name: 'Use environment' }).click();
  await command('chat').click();
  await expect.element(page.getByText('Hello from chat')).toBeVisible();

  window.dispatchEvent(new Event('fixture-change-host-scope'));
  await expect
    .poll(() =>
      invoke.mock.calls.some(([name, args]) => {
        const payload = args as { sessionId?: string; request?: HostAction } | undefined;
        return name === 'host_action' && payload?.request?.action === 'close' && payload.sessionId === 'session-one';
      }),
    )
    .toBe(true);
  await command('cloud').click();
  await expect.element(page.getByRole('dialog', { name: 'Choose a cloud environment' })).toBeVisible();
  expect(invoke).not.toHaveBeenCalledWith(
    'host_action',
    expect.objectContaining({
      sessionId: 'session-two',
      request: { action: 'open', mode: 'cloud', target: 'env-one' },
    }),
  );
  await expect.element(page.getByLabelText('Other fixture cloud')).toBeVisible();
});

it('surfaces pet outcomes and excludes unsupported host actions from the command catalog', async () => {
  invoke.mockImplementation(async (name, args) => {
    if (name === 'host_catalog') return { commands: ['pet'], environments: [], projects: [] } as never;
    const payload = args as { request?: HostAction } | undefined;
    if (name === 'host_action' && payload?.request?.action === 'pet') return { awake: true } as never;
    return undefined as never;
  });
  render(<Harness />);
  await expect.element(command('pet')).toBeVisible();
  await expect.element(command('cloud')).not.toBeInTheDocument();
  await command('pet').click();
  await expect.element(page.getByRole('status').filter({ hasText: 'Your pet is awake.' })).toBeVisible();
});

it('preserves a host message draft on uncertain delivery and never retries automatically', async () => {
  invoke.mockImplementation(async (name, args) => {
    if (name === 'host_catalog') return firstCatalog as never;
    if (name === 'host_action') {
      const request = (args as { request?: HostAction } | undefined)?.request;
      if (request?.action === 'open') return { chat: 'uncertain-handle', text: 'Host is ready' } as never;
      if (request?.action === 'send') throw new Error('Fixture host connection lost');
      return {} as never;
    }
    return undefined as never;
  });
  render(<Harness />);
  await command('chat').click();
  await expect.element(page.getByText('Host is ready')).toBeVisible();
  const input = page.getByRole('textbox', { name: 'Message host' });
  await input.fill('check this request');
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  await expect.element(input).toHaveValue('check this request');
  expect(page.getByRole('alert').element().textContent).toContain('Could not confirm delivery.');
  await expect
    .element(page.getByRole('list', { name: 'Host chat transcript' }).getByText('check this request'))
    .not.toBeInTheDocument();
  expect(
    invoke.mock.calls.filter(
      ([name, args]) =>
        name === 'host_action' && (args as { request?: HostAction } | undefined)?.request?.action === 'send',
    ),
  ).toHaveLength(1);
});
