import { useState } from 'react';
import { expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { openLink } from '../../src/bridge/client';
import { MarkdownBody } from '../../src/chat/MarkdownBody';
import { MessageEditor } from '../../src/chat/MessageEditor';
import { initialChat, type ChatState } from '../../src/chat/state';
import { render } from './render';

vi.mock(import('../../src/bridge/client'), async (importOriginal) => ({
  ...(await importOriginal()),
  openLink: vi.fn(),
}));

it('routes workspace links to an editor and web links to the mocked desktop bridge', async () => {
  const onOpenFile = vi.fn().mockResolvedValue(undefined);
  const report = vi.fn();
  vi.mocked(openLink).mockResolvedValue(undefined);
  render(
    <MarkdownBody
      text="[Source](main.rs:12) · [Docs](https://example.invalid/docs)"
      report={report}
      onOpenFile={onOpenFile}
    />,
  );

  await page.getByRole('link', { name: 'Source' }).click();
  expect(onOpenFile).toHaveBeenCalledExactlyOnceWith('./main.rs:12');
  expect(openLink).not.toHaveBeenCalled();
  await page.getByRole('link', { name: 'Docs' }).click();
  expect(openLink).toHaveBeenCalledExactlyOnceWith('https://example.invalid/docs');
  expect(report).not.toHaveBeenCalled();
});

function EditFixture({
  onRevert,
  onSend,
}: {
  onRevert: (turn: string) => Promise<void>;
  onSend: (text: string, clientId: string) => Promise<void>;
}) {
  const [chat, setChat] = useState<ChatState>(() => ({
    ...initialChat(
      {
        id: 'session',
        title: 'Fixture',
        cwd: '/fixture',
        created_at: 0,
        updated_at: 0,
        archived: false,
        state: 'idle',
      },
      'fixture',
      {
        mode: 'agent',
        model: 'fixture',
        effort: null,
        full_access: false,
        approval_policy: 'on-request',
        reviewer: 'user',
      },
      [],
    ),
    edit: { id: 'message', clientId: 'client', turn: 'turn', text: 'Original', removedTurns: ['turn'] },
  }));
  return chat.edit ? (
    <MessageEditor
      edit={chat.edit}
      update={(change) => setChat((state) => (typeof change === 'function' ? change(state) : { ...state, ...change }))}
      onRevert={onRevert}
      onSend={onSend}
      onReload={async () => {}}
      enabled
    />
  ) : (
    <p>Editor closed</p>
  );
}

it('blocks blank edits and resends a trimmed edit after reverting the selected turn', async () => {
  const calls: string[] = [];
  const revert = vi.fn(async (_turn: string) => {
    calls.push('revert');
  });
  const send = vi.fn(async (_text: string, _clientId: string) => {
    calls.push('send');
  });
  render(<EditFixture onRevert={revert} onSend={send} />);
  const input = page.getByRole('textbox', { name: 'Edit message' });
  const submit = page.getByRole('button', { name: 'Save & resend' });
  await expect.element(input).toHaveFocus();
  await input.fill('   ');
  await expect.element(submit).toBeDisabled();
  await input.fill('  Revised draft  ');
  await submit.click();
  await expect.element(page.getByText('Editor closed')).toBeVisible();
  expect(revert).toHaveBeenCalledExactlyOnceWith('turn');
  expect(send).toHaveBeenCalledExactlyOnceWith('Revised draft', 'client');
  expect(calls).toEqual(['revert', 'send']);
});

it('keeps a draft and offers history reload when a revert has an uncertain outcome', async () => {
  const send = vi.fn();
  const revert = vi.fn().mockRejectedValue({ message: 'Revert result unavailable', outcome_unknown: true });
  render(<EditFixture onRevert={revert} onSend={send} />);
  const input = page.getByRole('textbox', { name: 'Edit message' });
  await input.fill('Keep this draft');
  await page.getByRole('button', { name: 'Save & resend' }).click();
  await expect.element(page.getByRole('alert')).toHaveTextContent('Revert result unavailable');
  await expect.element(input).toHaveValue('Keep this draft');
  await expect.element(page.getByRole('button', { name: 'Reload history' })).toBeEnabled();
  expect(send).not.toHaveBeenCalled();
});
