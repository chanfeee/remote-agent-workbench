import { expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import type { SessionAction } from '../../src/bridge/session';
import { Questions } from '../../src/chat/Questions';
import type { Question } from '../../src/chat/state';
import { render } from './render';

const permission: Question = {
  id: '"rc:8:42"',
  threadId: 'child',
  subagent: true,
  interaction: {
    kind: 'permissions',
    reason: 'Read the fixture inputs and record the totals.',
    cwd: '/fixture/project',
    environment: 'fixture-worker',
    filesystem: [
      { access: 'read', kind: 'path', target: '/fixture/inputs' },
      { access: 'write', kind: 'special', target: 'project_roots (reports)' },
      { access: 'deny', kind: 'glob', target: '**/*.tmp' },
      { access: 'unrecognized', kind: 'unrecognized', target: null },
    ],
    filesystem_omitted: 0,
    glob_scan_max_depth: '4',
    network: 'disabled',
    network_scope_unrecognized: true,
    unrecognized: false,
  },
};

it('shows the request scope and waits for an explicit denial tied to its request ID', async () => {
  const onAction = vi
    .fn<(action: SessionAction) => Promise<void>>()
    .mockRejectedValueOnce(new Error('Codex is temporarily unavailable'))
    .mockResolvedValue(undefined);
  render(<Questions questions={[permission]} onAction={onAction} />);
  await expect.element(page.getByText('Permission request', { exact: true })).toBeVisible();
  for (const text of [
    'Subagent',
    'Read the fixture inputs and record the totals.',
    '/fixture/project',
    'fixture-worker',
    'Read · Path · /fixture/inputs',
    'Write · Special path · project_roots (reports)',
    'Deny · Glob pattern · **/*.tmp',
    'Unrecognized access · Unrecognized',
    'Glob scan depth limit (4)',
    'enabled: false',
    'Unrecognized network scope details',
  ]) {
    await expect.element(page.getByText(text, { exact: true })).toBeVisible();
  }
  await expect.element(page.getByRole('button', { name: 'Continue' })).not.toBeInTheDocument();
  await expect.element(page.getByRole('button', { name: 'Allow once' })).not.toBeInTheDocument();
  document.querySelector('form.question')!.dispatchEvent(new Event('submit', { cancelable: true, bubbles: true }));
  expect(onAction).not.toHaveBeenCalled();

  const deny = page.getByRole('button', { name: 'Deny permission request' });
  await deny.click();
  const expected = { action: 'interact', request: permission.id, answer: { action: 'decline', values: {} } };
  expect(onAction).toHaveBeenCalledExactlyOnceWith(expected);
  await expect.element(page.getByText('Codex is temporarily unavailable')).toBeVisible();
  await deny.click();
  expect(onAction).toHaveBeenNthCalledWith(2, expected);
});
