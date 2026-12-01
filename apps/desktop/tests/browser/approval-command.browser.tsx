import { expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import type { GuardianDeniedAction } from '../../src/bridge/denials';
import { useApprovalCommand } from '../../src/chat/composer/useApprovalCommand';
import { render } from './render';

vi.mock(import('../../src/bridge/client'), async (original) => ({ ...(await original()), call: vi.fn() }));
const invoke = vi.mocked(call);
const sessionId = 'approval-fixture-session';
const denied: GuardianDeniedAction = {
  review_id: 'review-fixture-1',
  target_item_id: 'item-fixture-1',
  turn_id: 'turn-fixture-1',
  received_at_ms: 100,
  risk_level: 'high',
  user_authorization: 'required',
  rationale: 'The harmless fixture command needs explicit permission.',
  action_kind: 'command',
  action_summary: '{\n  "type": "command",\n  "source": "shell",\n  "command": "printf fixture",\n  "cwd": "/tmp"\n}',
};

function mount() {
  function Fixture() {
    const approval = useApprovalCommand(sessionId);
    return (
      <>
        {approval.commands.map((command) => (
          <button key={command.name} type="button" onClick={() => void approval.run(command.name, '')}>
            /{command.name}
          </button>
        ))}
        {approval.dialog}
      </>
    );
  }
  render(<Fixture />);
}

it('requires explicit confirmation and sends only the selected review ID to native', async () => {
  invoke.mockImplementation((command) => {
    if (command === 'session_denials') return Promise.resolve([denied]) as never;
    if (command === 'session_approve_denial') return Promise.resolve(undefined) as never;
    return Promise.resolve(undefined) as never;
  });
  mount();

  await page.getByRole('button', { name: '/approve' }).click();
  await expect.element(page.getByText(denied.rationale)).toBeVisible();
  await expect.element(page.getByText('printf fixture', { exact: false })).toBeVisible();
  expect(invoke).toHaveBeenCalledExactlyOnceWith('session_denials', { id: sessionId });
  expect(invoke).not.toHaveBeenCalledWith('session_approve_denial', expect.anything());

  await page.getByRole('button', { name: 'Approve this exact action once' }).click();
  expect(invoke).toHaveBeenNthCalledWith(2, 'session_approve_denial', {
    id: sessionId,
    reviewId: denied.review_id,
  });
  await expect
    .element(page.getByRole('status'))
    .toHaveTextContent('The approval request was sent to Codex. Check the conversation for its result.');
});

it('does not expose a confirmation action when the trusted native list is empty', async () => {
  invoke.mockResolvedValue([]);
  mount();
  await page.getByRole('button', { name: '/approve' }).click();
  await expect.element(page.getByRole('status')).toHaveTextContent('No recent automatic review denials are available.');
  await expect.element(page.getByRole('button', { name: 'Approve this exact action once' })).toBeDisabled();
  expect(invoke).not.toHaveBeenCalledWith('session_approve_denial', expect.anything());
});
