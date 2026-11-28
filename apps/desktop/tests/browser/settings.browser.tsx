import { beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import { defaultAppPreferences } from '../../src/bridge/preferences';
import { GeneralSettings } from '../../src/settings/GeneralSettings';
import { acceptPreferences } from '../../src/settings/preferences';
import { ServerDialog } from '../../src/settings/ServerDialog';
import { server } from './fixtures';
import { render } from './render';

vi.mock(import('../../src/bridge/client'), async (original) => ({ ...(await original()), call: vi.fn() }));
const invoke = vi.mocked(call);
let revision = 0;
beforeEach(() => {
  invoke.mockReset();
  acceptPreferences({ ...defaultAppPreferences, revision: ++revision });
});

it('selects a theme, persists only the changed preference, and updates the selected button', async () => {
  invoke.mockResolvedValue({ ...defaultAppPreferences, revision: ++revision, theme: 'dark' });
  const report = vi.fn();
  render(<GeneralSettings report={report} />);
  const dark = page.getByRole('button', { name: 'Dark' });
  await dark.click();
  await expect.element(dark).toHaveAttribute('aria-pressed', 'true');
  await expect.element(page.getByRole('button', { name: 'System' })).toHaveAttribute('aria-pressed', 'false');
  expect(invoke).toHaveBeenCalledExactlyOnceWith('app_preferences', { patch: { theme: 'dark' } });
  expect(report).not.toHaveBeenCalled();
});

it('rolls back a conversation detail toggle and reports a failed save', async () => {
  const failure = new Error('Preferences no longer writable');
  invoke.mockRejectedValue(failure);
  const report = vi.fn();
  render(<GeneralSettings report={report} />);
  const toggle = page.getByRole('switch', { name: /^Weekly limit/ });
  await expect.element(toggle).not.toBeChecked();
  await toggle.click();
  await expect.poll(() => report.mock.calls.length).toBe(1);
  expect(report).toHaveBeenCalledWith(failure);
  expect(invoke).toHaveBeenCalledExactlyOnceWith('app_preferences', { patch: { weekly_limit: true } });
  await expect.element(toggle).not.toBeChecked();
});

it('validates required server fields and saves a direct connection without a proxy setting', async () => {
  const saved = vi.fn();
  invoke.mockResolvedValue(undefined);
  render(<ServerDialog server={null} onClose={vi.fn()} onSaved={saved} />);
  await expect.element(page.getByRole('button', { name: 'Trust remote identity' })).not.toBeInTheDocument();
  const add = page.getByRole('button', { name: 'Add server' });
  await add.click();
  expect(invoke).not.toHaveBeenCalled();
  await page.getByRole('textbox', { name: 'Name', exact: true }).fill('Fixture server');
  await page.getByRole('textbox', { name: 'SSH address' }).fill('tester@fixture.invalid');
  await expect.element(page.getByRole('spinbutton', { name: 'Port' })).toHaveValue(22);
  await expect.element(page.getByRole('textbox', { name: 'Remote proxy URL' })).not.toBeInTheDocument();
  await add.click();
  await expect.poll(() => saved.mock.calls.length).toBe(1);
  expect(invoke).toHaveBeenCalledExactlyOnceWith('server_save', {
    operationId: expect.any(String),
    input: {
      name: 'Fixture server',
      address: 'tester@fixture.invalid',
      port: 22,
      identity: null,
      password: null,
      settings: expect.arrayContaining([['proxy.mode', 'direct']]),
    },
  });
});

it('requires a valid proxy URL and keeps server inputs after a failed connection', async () => {
  invoke.mockRejectedValue(new Error('Fixture connection failed'));
  const saved = vi.fn();
  render(<ServerDialog server={null} onClose={vi.fn()} onSaved={saved} />);
  await page.getByRole('textbox', { name: 'Name', exact: true }).fill('Fixture server');
  const address = page.getByRole('textbox', { name: 'SSH address' });
  await address.fill('tester@fixture.invalid');
  await page.getByRole('checkbox', { name: 'Use a proxy for remote commands' }).click();
  const proxy = page.getByRole('textbox', { name: 'Remote proxy URL' });
  await proxy.fill('not a URL');
  const add = page.getByRole('button', { name: 'Add server' });
  await add.click();
  expect(invoke).not.toHaveBeenCalled();
  await proxy.fill('http://proxy.invalid:8080');
  await add.click();
  await expect.element(page.getByRole('alert')).toHaveTextContent('Fixture connection failed');
  await expect.element(address).toHaveValue('tester@fixture.invalid');
  await expect.element(proxy).toHaveValue('http://proxy.invalid:8080');
  expect(saved).not.toHaveBeenCalled();
  expect(invoke.mock.calls[0]).toEqual([
    'server_save',
    expect.objectContaining({
      input: expect.objectContaining({
        settings: expect.arrayContaining([
          ['proxy.mode', 'custom'],
          ['env.https_proxy', 'http://proxy.invalid:8080'],
          ['env.http_proxy', 'http://proxy.invalid:8080'],
        ]),
      }),
    }),
  ]);
});

it('updates the server name, address and port and retries a failed settings patch under the new name', async () => {
  const updated = {
    ...server,
    name: 'Renamed fixture',
    endpoint: { host: 'next-fixture.invalid', user: 'next-tester', port: 2222 },
  };
  let rejectPatch = true;
  invoke.mockImplementation(async (command, args) => {
    if (command === 'server_config') {
      if (args && 'updates' in args && args.updates !== null && rejectPatch) {
        rejectPatch = false;
        throw new Error('Fixture settings save failed');
      }
      return { saved_revision: 7, applied_revision: 7, items: [] };
    }
    if (command === 'server_authentication') return { identity: null, password_saved: false };
    if (command === 'server_update') return updated;
    throw new Error('Unexpected mock bridge command: ' + command);
  });
  const saved = vi.fn();
  render(<ServerDialog server={server} onClose={vi.fn()} onSaved={saved} />);
  const save = page.getByRole('button', { name: 'Save settings' });
  await expect.element(save).toBeEnabled();
  await page.getByRole('textbox', { name: 'Name', exact: true }).fill(' Renamed fixture ');
  await page.getByRole('textbox', { name: 'SSH address' }).fill(' next-tester@next-fixture.invalid ');
  await page.getByRole('spinbutton', { name: 'Port' }).fill('2222');
  await page.getByRole('spinbutton', { name: /^Retry attempts/ }).fill('5');
  await save.click();
  await expect.element(page.getByRole('alert')).toHaveTextContent('Fixture settings save failed');
  expect(saved).not.toHaveBeenCalled();
  await save.click();
  await expect.poll(() => saved.mock.calls.length).toBe(1);
  expect(invoke.mock.calls.filter(([command]) => command !== 'server_authentication')).toEqual([
    ['server_config', { name: server.name, updates: null, revision: null }],
    [
      'server_update',
      { name: server.name, nextName: updated.name, address: 'next-tester@next-fixture.invalid', port: 2222 },
    ],
    ['server_config', { name: updated.name, updates: [['reconnect.max_attempts', '5']], revision: 7 }],
    ['server_config', { name: updated.name, updates: [['reconnect.max_attempts', '5']], revision: 7 }],
  ]);
});

it('renames a server with an implicit SSH port without saving an empty settings patch', async () => {
  const original = { ...server, endpoint: { ...server.endpoint, port: null } };
  const updated = { ...original, name: 'Renamed fixture' };
  invoke.mockImplementation(async (command) => {
    if (command === 'server_config') return { saved_revision: 7, applied_revision: 7, items: [] };
    if (command === 'server_authentication') return { identity: null, password_saved: false };
    if (command === 'server_update') return updated;
    throw new Error('Unexpected mock bridge command: ' + command);
  });
  const saved = vi.fn();
  render(<ServerDialog server={original} onClose={vi.fn()} onSaved={saved} />);
  const save = page.getByRole('button', { name: 'Save settings' });
  await expect.element(save).toBeEnabled();
  await expect.element(page.getByRole('spinbutton', { name: 'Port' })).toHaveValue(22);
  await page.getByRole('textbox', { name: 'Name', exact: true }).fill(updated.name);
  await save.click();
  await expect.poll(() => saved.mock.calls.length).toBe(1);
  expect(invoke.mock.calls.filter(([command]) => command !== 'server_authentication')).toEqual([
    ['server_config', { name: server.name, updates: null, revision: null }],
    ['server_update', { name: server.name, nextName: updated.name, address: 'tester@fixture.invalid', port: null }],
  ]);
});

it('trusts the saved server and shows the session count beside the updated service data guidance', async () => {
  invoke.mockImplementation(async (command) => {
    if (command === 'server_config') return { saved_revision: 7, applied_revision: 7, items: [] };
    if (command === 'server_authentication') return { identity: null, password_saved: false };
    if (command === 'server_trust_identity')
      return { server: server.name, identity: 'new-identity', rebound_sessions: 2 };
    throw new Error('Unexpected mock bridge command: ' + command);
  });
  const saved = vi.fn();
  render(<ServerDialog server={server} onClose={vi.fn()} onSaved={saved} />);
  const dataDir = page.getByRole('textbox', { name: /^Remote service data directory/ });
  await expect.element(dataDir).toHaveAttribute('placeholder', '~/.local/share/remote-codex');
  await expect.element(page.getByText(/Shared cluster storage is supported/)).toBeVisible();
  await page.getByRole('button', { name: 'Trust remote identity' }).click();
  await expect.element(page.getByRole('status')).toHaveTextContent('Trusted remote identity (rebound 2 sessions)');
  expect(invoke).toHaveBeenLastCalledWith('server_trust_identity', {
    name: server.name,
    operationId: expect.any(String),
  });
  expect(saved).not.toHaveBeenCalled();
});
