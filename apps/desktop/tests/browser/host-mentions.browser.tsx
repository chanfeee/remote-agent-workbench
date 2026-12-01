import { Tooltip } from 'radix-ui';
import { useState } from 'react';
import { expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import type { ComposerReference, SessionAction } from '../../src/bridge/session';
import { Composer } from '../../src/chat/composer/Composer';
import { settings } from './app-fixture';
import { server } from './fixtures';
import { render } from './render';
import '../../src/styles/composer.css';

vi.mock(import('../../src/bridge/client'), async (original) => ({ ...(await original()), call: vi.fn() }));
const invoke = vi.mocked(call);
const context = 'host-mention-fixture';
const sessionId = 'host-mention-session';
const history: ComposerReference = {
  kind: 'host',
  name: 'Prior conversation',
  path: 'chatgpt-conversation://fixture-conversation-42',
};
const space: ComposerReference = {
  kind: 'host',
  name: 'Project space',
  path: 'space://fixture-space-7',
};
const browserTab: ComposerReference = {
  kind: 'host',
  name: 'Fixture browser tab',
  path: 'plugin://browser@openai-bundled?mention=tab-v1&browserId=iab-fixture&tabId=tab-3&title=Fixture%20browser%20tab&url=https%3A%2F%2Fexample.test%2F',
};
const hostReferences = [history, space, browserTab];

it('shows trusted host sources and submits selected history, Space, and tab references unchanged', async () => {
  invoke.mockImplementation((command, args) => {
    const payload = (args ?? {}) as Record<string, unknown>;
    if (command === 'composer_catalog') {
      return Promise.resolve({ items: payload.kind === 'mentions' ? hostReferences : [], warnings: [] }) as never;
    }
    if (command === 'file_find') {
      return Promise.resolve({ paths: [], next_cursor: null, truncated: false }) as never;
    }
    if (command === 'file_list') {
      return Promise.resolve({ entries: [], truncated: false }) as never;
    }
    return Promise.resolve(undefined) as never;
  });

  const action = vi.fn<(action: SessionAction) => Promise<void>>().mockResolvedValue(undefined);
  function Fixture() {
    const [draft, setDraft] = useState('');
    const [references, setReferences] = useState<ComposerReference[]>([]);
    return (
      <Tooltip.Provider>
        <Composer
          chat={{
            server: server.name,
            goal: null,
            turn: null,
            ready: true,
            models: [],
            composerMode: 'code',
            draft,
            settings,
          }}
          fileContext={context}
          sessionId={sessionId}
          setDraft={setDraft}
          setComposerMode={vi.fn()}
          onAction={action}
          onStatus={vi.fn()}
          references={references}
          setReferences={setReferences}
        />
      </Tooltip.Provider>
    );
  }
  render(<Fixture />);

  const input = page.getByRole('textbox', { name: 'Message Codex' });
  await input.click();
  await input.fill('@Fixture');
  const menu = page.getByRole('listbox', { name: 'Workspace files' });
  await expect.element(menu.getByRole('option', { name: /Fixture browser tab.*Browser tab/u })).toBeVisible();

  await input.fill('@Prior');
  await expect.element(menu.getByRole('option', { name: /Prior conversation.*ChatGPT/u })).toBeVisible();
  await userEvent.keyboard('{Enter}');

  await input.fill('@Prior conversation @Project');
  await expect.element(menu.getByRole('option', { name: /Project space.*Space/u })).toBeVisible();
  await userEvent.keyboard('{Enter}');

  await page.getByRole('button', { name: 'Send message' }).click();

  expect(action).toHaveBeenCalledExactlyOnceWith({
    action: 'submit',
    text: '@Prior conversation @Project space',
    references: [history, space],
  });
  expect(invoke).toHaveBeenCalledWith('composer_catalog', { sessionId, context, kind: 'mentions' });
});
