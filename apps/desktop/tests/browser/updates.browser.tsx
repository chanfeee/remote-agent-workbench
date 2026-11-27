import { beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import type { UpdateSnapshot } from '../../src/bridge/updates';
import { UpdatesSettings } from '../../src/settings/UpdatesSettings';
import { useDialog } from '../../src/ui/useDialog';
import { render } from './render';

const bridge = vi.hoisted(() => ({ invoke: vi.fn(), install: vi.fn() }));
vi.mock(import('../../src/bridge/client'), async (original) => ({ ...(await original()), call: bridge.invoke }));
vi.mock(import('../../src/bridge/updates'), async (original) => ({
  ...(await original()),
  installUpdate: bridge.install,
}));

const base: UpdateSnapshot = {
  mode: 'notify',
  last_checked: null,
  latest: null,
  current_version: '0.8.2',
  installed_version: '0.8.2',
  path: '/fixture/app',
  can_install: false,
  busy: false,
  available: false,
  restart_required: false,
};
const release = { version: '9.0.0', url: 'https://example.invalid/releases' };
let snapshot: UpdateSnapshot;
beforeEach(() => {
  snapshot = base;
  bridge.install.mockReset();
  bridge.invoke.mockReset().mockImplementation(async (name, args) => {
    switch (name) {
      case 'update_status':
        return snapshot;
      case 'update_configure':
        return (snapshot = { ...snapshot, mode: args.mode });
      case 'update_check':
        return (snapshot = { ...snapshot, latest: release, available: true });
      case 'external_link':
        return undefined;
      case 'restart_app':
        return args.force
          ? { status: 'closing' }
          : { status: 'confirmation_required', sessions: 2, terminals: 1, transfers: 0 };
      default:
        throw new Error('Unexpected mock command: ' + name);
    }
  });
});

function mountUpdates() {
  const busy = vi.fn();
  function Fixture() {
    const dialog = useDialog();
    return (
      <>
        <UpdatesSettings ask={dialog.ask} onBusy={busy} />
        {dialog.dialog}
      </>
    );
  }
  render(<Fixture />);
  return busy;
}

it('changes update mode and checks a development build without installing a release', async () => {
  mountUpdates();
  const mode = page.getByRole('combobox', { name: 'Update mode' });
  await mode.click();
  await page.getByRole('option', { name: 'Check manually' }).click();
  await expect.element(mode).toHaveTextContent('Check manually');
  expect(bridge.invoke).toHaveBeenCalledWith('update_configure', { mode: 'manual' });
  await page.getByRole('button', { name: 'Check for Updates' }).click();
  const available = page.getByRole('dialog', { name: 'Update available' });
  await available.getByRole('button', { name: 'Open Releases' }).click();
  await expect.element(available).not.toBeInTheDocument();
  expect(bridge.invoke).toHaveBeenCalledWith('external_link', { url: release.url });
  expect(bridge.install).not.toHaveBeenCalled();
});

it('reports update check errors and re-enables the check button', async () => {
  mountUpdates();
  const check = page.getByRole('button', { name: 'Check for Updates' });
  await expect.element(check).toBeEnabled();
  bridge.invoke.mockRejectedValueOnce(new Error('Fixture network failed'));
  await check.click();
  await expect.element(page.getByRole('alert')).toHaveTextContent('Fixture network failed');
  await expect.element(check).toBeEnabled();
});

it('shows mock install progress, defers restart, then confirms interruption of active tasks', async () => {
  snapshot = { ...base, can_install: true, latest: release, available: true };
  let finish!: (value: UpdateSnapshot) => void;
  bridge.install.mockImplementation((progress) => {
    progress({ phase: 'Downloading fixture', received: 1, total: 2 });
    return new Promise<UpdateSnapshot>((resolve) => {
      finish = resolve;
    });
  });
  const busy = mountUpdates();
  await page.getByRole('button', { name: 'Update App' }).click();
  await expect.element(page.getByRole('status').getByText('Downloading fixture · 50%', { exact: true })).toBeVisible();
  snapshot = { ...snapshot, available: false, restart_required: true, pending_version: release.version };
  finish(snapshot);
  const restartPrompt = page.getByRole('dialog', { name: 'Restart to update?' });
  await restartPrompt.getByRole('button', { name: 'Later' }).click();
  expect(bridge.invoke.mock.calls.some(([name]) => name === 'restart_app')).toBe(false);
  const restart = page.getByRole('button', { name: 'Restart now', exact: true });
  await restart.click();
  const guard = page.getByRole('dialog', { name: 'Tasks are still running' });
  await expect.element(guard.getByText(/2 active sessions and 1 open terminal/)).toBeVisible();
  await guard.getByRole('button', { name: 'Cancel' }).click();
  expect(bridge.invoke.mock.calls.filter(([name]) => name === 'restart_app')).toEqual([
    ['restart_app', { force: false }],
  ]);
  await restart.click();
  await guard.getByRole('button', { name: 'Restart anyway' }).click();
  expect(bridge.invoke.mock.calls.filter(([name]) => name === 'restart_app')).toEqual([
    ['restart_app', { force: false }],
    ['restart_app', { force: false }],
    ['restart_app', { force: true }],
  ]);
  expect(busy).toHaveBeenCalledWith(true);
});
