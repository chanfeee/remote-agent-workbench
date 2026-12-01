import { useState } from 'react';
import { beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import { FeedbackDialog } from '../../src/chat/composer/FeedbackDialog';
import { IdeContextProvider, useIdeContext } from '../../src/chat/composer/ideContext';
import { MemoryDialog } from '../../src/chat/composer/MemoryDialog';
import { render } from './render';

vi.mock(import('../../src/bridge/client'), async (original) => ({ ...(await original()), call: vi.fn() }));
const invoke = vi.mocked(call);
beforeEach(() => invoke.mockReset());

it('sends feedback only on confirmation and excludes diagnostics by default', async () => {
  const close = vi.fn();
  render(<FeedbackDialog sessionId="fixture-chat" onClose={close} />);
  await page.getByRole('button', { name: 'Cancel' }).click();
  expect(close).toHaveBeenCalledOnce();
  expect(invoke).not.toHaveBeenCalled();
  await page.getByRole('textbox').fill('fixture feedback');
  await page.getByRole('button', { name: 'Send feedback' }).click();
  expect(invoke).toHaveBeenCalledWith('composer_feedback', {
    reason: 'fixture feedback',
    includeLogs: false,
    sessionId: null,
  });
});

it('includes the chosen chat only when diagnostic logs are selected', async () => {
  render(<FeedbackDialog sessionId="fixture-chat" onClose={() => {}} />);
  await page.getByRole('textbox').fill('with test logs');
  await page.getByRole('checkbox').click();
  await page.getByRole('button', { name: 'Send feedback' }).click();
  expect(invoke).toHaveBeenCalledWith('composer_feedback', {
    reason: 'with test logs',
    includeLogs: true,
    sessionId: 'fixture-chat',
  });
});

it('keeps memory changes scoped to the selected chat and reports unavailable settings', async () => {
  invoke.mockResolvedValueOnce(false as never).mockResolvedValueOnce(true as never);
  const close = vi.fn();
  render(<MemoryDialog sessionId="fixture-chat" onClose={close} />);
  await page.getByRole('button', { name: 'Allow memories' }).click();
  await expect.element(page.getByText('Memories are unavailable for this chat.')).toBeVisible();
  expect(close).not.toHaveBeenCalled();
  await page.getByRole('button', { name: 'Disable memories' }).click();
  expect(invoke.mock.calls).toEqual([
    ['session_memory', { id: 'fixture-chat', enabled: true }],
    ['session_memory', { id: 'fixture-chat', enabled: false }],
  ]);
  await expect.poll(() => close.mock.calls.length).toBe(1);
});

it('shares the active remote editor path only in the chat that opted in', async () => {
  function Consumer() {
    const ide = useIdeContext();
    return (
      <>
        <button onClick={ide.toggle}>Toggle editor sharing</button>
        <output>{ide.annotate('question')}</output>
      </>
    );
  }
  function Fixture() {
    const [scope, setScope] = useState('first');
    const workspace = { id: 'workspace', kind: 'workspace' as const, server: 'test', path: '/fixture' };
    const tab = {
      status: 'ready' as const,
      context: 'workspace',
      server: 'test',
      root: '/fixture',
      key: 'tab',
      path: 'example.txt',
      text: 'unselected fixture text',
      original: '',
      revision: 'v1',
      saving: false,
    };
    return (
      <IdeContextProvider
        scope={scope}
        workspace={workspace}
        visible
        files={{
          tabs: [tab],
          selected: { workspace: 'tab' },
          diff: null,
        }}
      >
        <Consumer />
        <button onClick={() => setScope('second')}>Other chat</button>
      </IdeContextProvider>
    );
  }
  render(<Fixture />);
  const result = page.getByRole('status');
  await expect.poll(() => result.element().textContent).toBe('question');
  await page.getByRole('button', { name: 'Toggle editor sharing' }).click();
  await expect.poll(() => result.element().textContent).toContain('/fixture/example.txt');
  expect(result.element().textContent).not.toContain('unselected fixture text');
  await page.getByRole('button', { name: 'Other chat' }).click();
  await expect.poll(() => result.element().textContent).toBe('question');
});
