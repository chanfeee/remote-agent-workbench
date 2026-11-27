import { Tooltip } from 'radix-ui';
import { useState } from 'react';
import { expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import type { ComposerMode, SessionAction } from '../../src/bridge/session';
import { AsyncQuestions } from '../../src/chat/AsyncQuestions';
import { Composer } from '../../src/chat/composer/Composer';
import type { ComposerState } from '../../src/chat/composer/model';
import { Questions } from '../../src/chat/Questions';
import type { Message, Question } from '../../src/chat/state';
import { render } from './render';

const approval: Question = { id: 'approval', description: 'Run the fixture command?' };

it('sends an allow-once decision with the correct approval request ID', async () => {
  const action = vi.fn().mockResolvedValue(undefined);
  render(<Questions questions={[approval]} onAction={action} />);
  await page.getByRole('button', { name: 'Allow once' }).click();
  expect(action).toHaveBeenCalledExactlyOnceWith({ action: 'approve', request: 'approval', decision: 'accept_once' });
});

it('cancels an approval and displays an error when the action fails', async () => {
  const action = vi.fn().mockRejectedValue(new Error('Approval expired'));
  render(<Questions questions={[approval]} onAction={action} />);
  await page.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(page.getByRole('alert')).toHaveTextContent('Approval expired');
  await expect.element(page.getByRole('button', { name: 'Cancel' })).toBeEnabled();
  expect(action).toHaveBeenCalledExactlyOnceWith({ action: 'approve', request: 'approval', decision: 'cancel' });
});

it('requires an answer before continuing and submits the selected and custom answers', async () => {
  const action = vi.fn().mockResolvedValue(undefined);
  const questions: Question[] = [
    {
      id: 'form',
      interaction: {
        kind: 'questions',
        fields: [
          {
            id: 'scope',
            label: 'Scope',
            description: '',
            kind: 'string',
            required: true,
            choices: ['Small', 'Large'],
            secret: false,
          },
          {
            id: 'reason',
            label: 'Reason',
            description: '',
            kind: 'string',
            required: true,
            choices: [],
            secret: false,
          },
        ],
      },
    },
  ];
  render(<Questions questions={questions} onAction={action} />);
  const submit = page.getByRole('button', { name: 'Continue' });
  await expect.element(submit).toBeDisabled();
  await page.getByRole('radio', { name: 'Large' }).click();
  await page.getByRole('textbox', { name: 'Reason — your answer' }).fill('Fixture request');
  await submit.click();
  expect(action).toHaveBeenCalledExactlyOnceWith({
    action: 'interact',
    request: 'form',
    answer: { action: 'accept', values: { scope: 'Large', reason: 'Fixture request' } },
  });
});

it('formats asynchronous answers in question order and trims free text', async () => {
  const message: Message = {
    id: 'request',
    role: 'assistant',
    text: '',
    questions: [
      { title: 'Scope', options: ['Small', 'Large'] },
      { title: 'Reason', options: [] },
    ],
  };
  const answer = vi.fn().mockResolvedValue(undefined);
  render(<AsyncQuestions message={message} onAnswer={answer} />);
  const submit = page.getByRole('button', { name: 'Submit' });
  await expect.element(submit).toBeDisabled();
  await page.getByRole('radio', { name: 'Large' }).click();
  await page.getByRole('textbox', { name: 'Reason — your answer' }).fill('  Try the fixture  ');
  await submit.click();
  expect(answer).toHaveBeenCalledExactlyOnceWith(message, 'Scope\nLarge\n\nReason\nTry the fixture');
});

function mountComposer(chat: Partial<ComposerState> = {}) {
  const action = vi.fn<(action: SessionAction) => Promise<void>>().mockResolvedValue(undefined);
  const status = vi.fn();
  function Fixture() {
    const [draft, setDraft] = useState(chat.draft ?? '');
    const [mode, setMode] = useState<ComposerMode>(chat.composerMode ?? 'code');
    return (
      <Tooltip.Provider>
        <Composer
          chat={{
            server: 'fixture',
            goal: null,
            turn: null,
            ready: true,
            models: [],
            ...chat,
            draft,
            composerMode: mode,
            settings: {
              mode: mode === 'plan' ? 'plan' : 'agent',
              model: null,
              effort: null,
              full_access: false,
              approval_policy: 'on-request',
              reviewer: 'user',
            },
          }}
          setDraft={setDraft}
          setComposerMode={setMode}
          onAction={action}
          onStatus={status}
        />
      </Tooltip.Provider>
    );
  }
  render(<Fixture />);
  return { action, status, input: page.getByRole('textbox', { name: 'Message Codex' }) };
}

it('inserts a newline with Shift+Enter and submits an ordinary message with Enter', async () => {
  const { action, input } = mountComposer();
  await input.fill('First line');
  await userEvent.keyboard('{Shift>}{Enter}{/Shift}');
  await userEvent.keyboard('Second line');
  await expect.element(input).toHaveValue('First line\nSecond line');
  expect(action).not.toHaveBeenCalled();
  await userEvent.keyboard('{Enter}');
  expect(action).toHaveBeenCalledExactlyOnceWith({ action: 'submit', text: 'First line\nSecond line' });
});

it('uses slash-command selection to switch to plan mode without sending a chat message', async () => {
  const { action, input } = mountComposer();
  await input.fill('/pl');
  await expect.element(page.getByRole('option', { name: /^\/plan/ })).toHaveAttribute('aria-selected', 'true');
  await userEvent.keyboard('{Enter}');
  await expect.element(input).toHaveAttribute('placeholder', 'What would you like to plan?');
  await expect.element(input).toHaveValue('');
  expect(action).toHaveBeenCalledExactlyOnceWith({ action: 'settings', settings: { mode: 'plan' } });
});

it('routes a follow-up and stop action to the active turn', async () => {
  const { action, input } = mountComposer({ turn: 'running-turn' });
  await input.fill('  Adjust the result  ');
  await page.getByRole('button', { name: 'Send follow-up' }).click();
  await page.getByRole('button', { name: 'Stop task' }).click();
  expect(action.mock.calls).toEqual([
    [{ action: 'steer', turn: 'running-turn', text: 'Adjust the result' }],
    [{ action: 'interrupt', turn: 'running-turn' }],
  ]);
});

it('shows an error and leaves the draft editable after a failed submission', async () => {
  const { action, input } = mountComposer();
  action.mockRejectedValueOnce(new Error('Fixture disconnected'));
  await input.fill('Keep my draft');
  await page.getByRole('button', { name: 'Send message' }).click();
  await expect.element(page.getByRole('alert')).toHaveTextContent('Fixture disconnected');
  await expect.element(input).toHaveValue('Keep my draft');
  await expect.element(page.getByRole('button', { name: 'Send message' })).toBeEnabled();
});

it('collects boolean and multiple-choice MCP form values in the bridge wire format', async () => {
  const action = vi.fn().mockResolvedValue(undefined);
  render(
    <Questions
      questions={[
        {
          id: 'mcp-form',
          interaction: {
            kind: 'mcp_form',
            server: 'fixture',
            message: 'Select fixture inputs',
            fields: [
              {
                id: 'opt_in',
                label: 'Opt in',
                description: '',
                kind: 'boolean',
                required: true,
                choices: [],
                secret: false,
              },
              {
                id: 'tags',
                label: 'Tags',
                description: '',
                kind: 'array',
                required: false,
                choices: ['alpha', 'beta'],
                secret: false,
              },
            ],
          },
        },
      ]}
      onAction={action}
    />,
  );
  const continueButton = page.getByRole('button', { name: 'Continue' });
  await continueButton.click();
  expect(action).not.toHaveBeenCalled();
  await page.getByRole('combobox', { name: /^Opt in/ }).selectOptions('true');
  await page.getByRole('listbox', { name: 'Tags' }).selectOptions(['alpha', 'beta']);
  await continueButton.click();
  expect(action).toHaveBeenCalledExactlyOnceWith({
    action: 'interact',
    request: 'mcp-form',
    answer: { action: 'accept', values: { opt_in: 'true', tags: '["alpha","beta"]' } },
  });
});

it('offers cancellation only for unsupported interaction requests', async () => {
  const action = vi.fn().mockResolvedValue(undefined);
  render(
    <Questions
      questions={[{ id: 'unsupported', interaction: { kind: 'unsupported', message: 'Unsupported fixture request' } }]}
      onAction={action}
    />,
  );
  await expect.element(page.getByText('Unsupported fixture request', { exact: true })).toBeVisible();
  await expect.element(page.getByRole('button', { name: 'Continue' })).not.toBeInTheDocument();
  await page.getByRole('button', { name: 'Cancel' }).click();
  expect(action).toHaveBeenCalledExactlyOnceWith({
    action: 'interact',
    request: 'unsupported',
    answer: { action: 'cancel', values: {} },
  });
});

it('keeps IME candidate confirmation from sending a message', async () => {
  const { action, input } = mountComposer();
  await input.fill('输入中的内容');
  const element = input.element();
  element.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
  element.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', isComposing: true, bubbles: true }));
  expect(action).not.toHaveBeenCalled();
  element.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true }));
  element.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', keyCode: 229, bubbles: true }));
  expect(action).not.toHaveBeenCalled();
  await userEvent.keyboard('{Enter}');
  expect(action).toHaveBeenCalledExactlyOnceWith({ action: 'submit', text: '输入中的内容' });
});
