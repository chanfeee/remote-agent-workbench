import { expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import App from '../../src/app/App';
import type { Commands } from '../../src/bridge/commands';
import { defaultAppPreferences } from '../../src/bridge/preferences';
import type { AppEvent, Preferences } from '../../src/bridge/types';
import { preferences, update } from './app-fixture';
import { fixturesCatalog } from './fixtures';
import { render } from './render';

const bridge = vi.hoisted(() => ({
  invoke: vi.fn(),
  listeners: new Set<(event: AppEvent) => unknown>(),
}));
vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: bridge.invoke,
  attach: async () => null,
  listen: (fn: (event: AppEvent) => unknown) => {
    bridge.listeners.add(fn);
    return () => {
      bridge.listeners.delete(fn);
    };
  },
  watchFullscreen: (update: (value: boolean) => void) => {
    update(false);
    return () => {};
  },
  onFileDrag: async () => () => {},
}));

function emit(event: AppEvent) {
  for (const listener of bridge.listeners) listener(event);
}

it('keeps configuration outcomes separate by server and ignores older revisions', async () => {
  bridge.invoke.mockImplementation(async (command: keyof Commands, args?: { value?: Preferences }) => {
    switch (command) {
      case 'app_preferences':
        return defaultAppPreferences;
      case 'preferences':
        return args?.value ?? preferences;
      case 'catalog':
        return fixturesCatalog;
      case 'update_status':
        return update;
      case 'transfer_list':
        return [];
      case 'host_catalog':
        return { commands: [], environments: [], projects: [] };
      default:
        throw new Error('Unexpected mock bridge command: ' + command);
    }
  });
  render(<App />);
  await expect.element(page.getByRole('region', { name: 'Start working' })).toBeVisible();
  const pending = 'Server settings saved locally. Remote synchronization is pending.';
  const applied = 'Server settings applied remotely.';
  const conflict = 'Server settings were saved locally, but the remote configuration revision conflicts with them.';
  const unconfirmed = 'Server settings were saved locally. Remote application could not be confirmed.';
  const sync = (
    server: string,
    revision: number,
    status: 'pending' | 'applied' | 'conflict' | 'unconfirmed',
    message: string,
  ) => emit({ kind: 'configuration_sync', server_id: `id-${server}`, server, revision, status, message });
  const primary = page.getByRole('status', { name: 'fixture-a' });
  const secondary = page.getByRole('status', { name: 'fixture-b' });
  sync('fixture-a', 2, 'pending', pending);
  sync('fixture-b', 1, 'pending', pending);
  sync('fixture-a', 3, 'pending', pending);
  sync('fixture-a', 2, 'applied', applied);
  sync('fixture-b', 1, 'applied', applied);
  await expect.element(primary).toHaveTextContent(`fixture-a ${pending}`);
  await expect.element(secondary).toHaveTextContent(`fixture-b ${applied}`);
  sync('fixture-a', 3, 'applied', applied);
  sync('fixture-a', 3, 'pending', pending);
  await expect.element(primary).toHaveTextContent(`fixture-a ${applied}`);
  sync('fixture-a', 4, 'conflict', conflict);
  sync('fixture-a', 3, 'applied', applied);
  const failure = page.getByRole('alert', { name: 'fixture-a' });
  await expect.element(failure).toHaveTextContent(`fixture-a ${conflict} Revision 4`);
  await failure.getByRole('button', { name: 'Dismiss notice' }).click();
  sync('fixture-a', 4, 'pending', pending);
  await expect.element(failure).not.toBeInTheDocument();
  sync('fixture-a', 5, 'unconfirmed', unconfirmed);
  await expect.element(failure).toHaveTextContent(`fixture-a ${unconfirmed}`);
  await expect.element(secondary).toHaveTextContent(`fixture-b ${applied}`);
});
