import { beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import App from '../../src/app/App';
import { attach, call } from '../../src/bridge/client';
import { defaultAppPreferences } from '../../src/bridge/preferences';
import type { AppEvent } from '../../src/bridge/types';
import { GeneralSettings } from '../../src/settings/GeneralSettings';
import { acceptPreferences } from '../../src/settings/preferences';
import { ServerDialog } from '../../src/settings/ServerDialog';
import { catalog, emptyHostCatalog, preferences, update, workspace } from './app-fixture';
import { entry, server } from './fixtures';
import { render } from './render';
import '../../src/styles/editor.css';
import '../../src/styles/theme.css';

const listeners = vi.hoisted(() => new Set<(event: AppEvent) => unknown>());
vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  attach: vi.fn(),
  call: vi.fn(),
  listen: (fn: (event: AppEvent) => unknown) => {
    listeners.add(fn);
    return () => {
      listeners.delete(fn);
    };
  },
  onFileDrag: async () => () => {},
  watchFullscreen: () => () => {},
}));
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

it('switches the RAW interface between English and Simplified Chinese without reloading', async () => {
  vi.mocked(attach).mockResolvedValue(null);
  let saved = { ...defaultAppPreferences, revision };
  const broadcast = () => {
    for (const listener of listeners) listener({ kind: 'app_preferences_changed', preferences: saved });
  };
  invoke.mockImplementation(async (command, args) => {
    switch (command) {
      case 'app_preferences':
        if (args && 'patch' in args && args.patch) {
          saved = { ...saved, ...args.patch, revision: ++revision };
          broadcast();
        }
        return saved;
      case 'preferences':
        return preferences;
      case 'catalog':
        return { ...catalog, servers: [], workspaces: [], sessions: [] };
      case 'host_catalog':
        return emptyHostCatalog;
      case 'update_status':
        return update;
      case 'transfer_list':
        return [];
      default:
        throw new Error('Unexpected mock bridge command: ' + command);
    }
  });

  render(<App />);
  await expect.element(page.getByRole('heading', { name: 'Welcome to RAW' })).toBeVisible();
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const language = page.getByRole('group', { name: 'Language' });
  const chinese = language.getByRole('button', { name: '简体中文' });
  await chinese.click();
  const settings = page.getByRole('dialog', { name: '设置' });
  await expect.element(settings.getByRole('button', { name: '通用' })).toBeVisible();
  await expect.element(settings.getByRole('button', { name: '简体中文' })).toHaveAttribute('aria-pressed', 'true');
  expect(document.documentElement.lang).toBe('zh-CN');
  expect(invoke).toHaveBeenCalledWith('app_preferences', { patch: { language: 'zh-CN' } });
  await settings.getByRole('button', { name: '关闭', exact: true }).click();

  await expect.element(page.getByRole('button', { name: '工作区', exact: true })).toBeVisible();
  await expect.element(page.getByRole('heading', { name: '欢迎使用 RAW' })).toBeVisible();
  await expect.element(page.getByLabelText('工作区状态').getByRole('status')).toHaveTextContent('尚未选择工作区');
  await page.getByRole('button', { name: '添加服务器…', exact: true }).click();
  const serverDialog = page.getByRole('dialog', { name: '添加服务器' });
  await expect.element(serverDialog.getByRole('textbox', { name: /^SSH 地址/ })).toBeVisible();

  saved = { ...saved, language: 'en', revision: ++revision };
  broadcast();
  const englishServer = page.getByRole('dialog', { name: 'Add server' });
  await expect.element(englishServer.getByRole('textbox', { name: /^SSH address/ })).toBeVisible();
  saved = { ...saved, language: 'zh-CN', revision: ++revision };
  broadcast();
  await serverDialog.getByRole('button', { name: '取消' }).click();

  await page.getByRole('button', { name: '设置', exact: true }).click();
  await page.getByRole('group', { name: '语言' }).getByRole('button', { name: 'English' }).click();
  const englishSettings = page.getByRole('dialog', { name: 'Settings' });
  await expect.element(englishSettings.getByRole('button', { name: 'General' })).toBeVisible();
  expect(document.documentElement.lang).toBe('en');
  expect(invoke).toHaveBeenCalledWith('app_preferences', { patch: { language: 'en' } });
  await englishSettings.getByRole('button', { name: 'Close', exact: true }).click();
  await expect.element(page.getByRole('heading', { name: 'Welcome to RAW' })).toBeVisible();
  await expect
    .element(page.getByLabelText('Workspace status').getByRole('status'))
    .toHaveTextContent('No workspace selected');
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
  await page.getByRole('textbox', { name: /^SSH address/ }).fill('tester@fixture.invalid');
  await expect.element(page.getByRole('spinbutton', { name: /^Port/ })).toHaveValue(null);
  await expect.element(page.getByLabelText(/Password/)).not.toBeInTheDocument();
  await expect.element(page.getByRole('textbox', { name: /^SSH key/ })).not.toBeInTheDocument();
  await expect.element(page.getByRole('textbox', { name: 'Remote proxy URL' })).not.toBeInTheDocument();
  await add.click();
  await expect.poll(() => saved.mock.calls.length).toBe(1);
  expect(invoke).toHaveBeenCalledExactlyOnceWith('server_save', {
    operationId: expect.any(String),
    input: {
      name: 'Fixture server',
      address: 'tester@fixture.invalid',
      port: null,
      settings: expect.arrayContaining([['proxy.mode', 'direct']]),
    },
  });
});

it('requires a valid proxy URL and keeps server inputs after a failed connection', async () => {
  invoke.mockRejectedValue(new Error('Fixture connection failed'));
  const saved = vi.fn();
  render(<ServerDialog server={null} onClose={vi.fn()} onSaved={saved} />);
  await page.getByRole('textbox', { name: 'Name', exact: true }).fill('Fixture server');
  const address = page.getByRole('textbox', { name: /^SSH address/ });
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
    if (command === 'server_authentication') return { password_saved: false };
    if (command === 'server_update') return updated;
    throw new Error('Unexpected mock bridge command: ' + command);
  });
  const saved = vi.fn();
  const changed = vi.fn();
  render(<ServerDialog server={server} onClose={vi.fn()} onSaved={saved} onServerChanged={changed} />);
  const save = page.getByRole('button', { name: 'Save settings' });
  await expect.element(save).toBeEnabled();
  await page.getByRole('textbox', { name: 'Name', exact: true }).fill(' Renamed fixture ');
  await page.getByRole('textbox', { name: /^SSH address/ }).fill(' next-tester@next-fixture.invalid ');
  await page.getByRole('spinbutton', { name: /^Port/ }).fill('2222');
  await page.getByRole('spinbutton', { name: /^Retry attempts/ }).fill('5');
  await save.click();
  await expect.element(page.getByRole('alert')).toHaveTextContent('Fixture settings save failed');
  expect(saved).not.toHaveBeenCalled();
  expect(changed).toHaveBeenCalledExactlyOnceWith(server.name, updated.name);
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

it.each([null, 2222])('renames a server with port %s and saves a blank port as null', async (port) => {
  const original = { ...server, endpoint: { ...server.endpoint, port } };
  const updated = { ...server, name: 'Renamed fixture', endpoint: { ...server.endpoint, port: null } };
  invoke.mockImplementation(async (command) => {
    if (command === 'server_config') return { saved_revision: 7, applied_revision: 7, items: [] };
    if (command === 'server_authentication') return { password_saved: false };
    if (command === 'server_update') return updated;
    throw new Error('Unexpected mock bridge command: ' + command);
  });
  const saved = vi.fn();
  render(<ServerDialog server={original} onClose={vi.fn()} onSaved={saved} />);
  const save = page.getByRole('button', { name: 'Save settings' });
  await expect.element(save).toBeEnabled();
  const portInput = page.getByRole('spinbutton', { name: /^Port/ });
  await expect.element(portInput).toHaveValue(port);
  if (port !== null) await portInput.fill('');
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
    if (command === 'server_authentication') return { password_saved: false };
    if (command === 'server_trust_identity')
      return { server: server.name, identity: 'new-identity', rebound_sessions: 2 };
    throw new Error('Unexpected mock bridge command: ' + command);
  });
  const saved = vi.fn();
  const changed = vi.fn();
  render(<ServerDialog server={server} onClose={vi.fn()} onSaved={saved} onServerChanged={changed} />);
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
  expect(changed).toHaveBeenCalledExactlyOnceWith(server.name, server.name);
});

it('keeps the workspace handle on a rejected edit and opens a fresh handle after an endpoint update', async () => {
  vi.mocked(attach).mockResolvedValue({ kind: 'workspace', server: server.name, path: workspace.path });
  let edited = false;
  const updated = { ...server, endpoint: { ...server.endpoint, host: 'next-fixture.invalid' } };
  invoke.mockImplementation(async (command, args) => {
    switch (command) {
      case 'app_preferences':
        return defaultAppPreferences;
      case 'preferences':
        return preferences;
      case 'catalog':
        return edited ? { ...catalog, servers: [updated] } : catalog;
      case 'host_catalog':
        return emptyHostCatalog;
      case 'update_status':
        return update;
      case 'workspace_open':
        return { ...workspace, id: edited ? 'fresh-workspace' : 'original-workspace' };
      case 'file_list':
        return { entries: [], truncated: false };
      case 'transfer_list':
        return [];
      case 'server_config':
        return { saved_revision: 7, applied_revision: 7, items: [] };
      case 'server_authentication':
        return { password_saved: false };
      case 'server_update':
        if (args && 'address' in args && args.address === 'invalid address') throw new Error('Invalid SSH address');
        edited = true;
        return updated;
      default:
        throw new Error('Unexpected mock bridge command: ' + command);
    }
  });
  render(<App />);
  const fileLists = () => invoke.mock.calls.filter(([command]) => command === 'file_list');
  await expect.poll(fileLists).toContainEqual(['file_list', { context: 'original-workspace', path: '' }]);
  await page.getByRole('treeitem', { name: /^fixture/ }).click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Server settings…' }).click();
  const address = page.getByRole('textbox', { name: /^SSH address/ });
  const save = page.getByRole('button', { name: 'Save settings' });
  await address.fill('invalid address');
  await save.click();
  await expect.element(page.getByRole('alert')).toHaveTextContent('Invalid SSH address');
  await page.getByRole('button', { name: 'Cancel' }).click();
  await page.getByRole('button', { name: 'Refresh files' }).click();
  await expect.poll(() => fileLists().length).toBe(2);
  expect(fileLists()[1]).toEqual(['file_list', { context: 'original-workspace', path: '' }]);
  await page.getByRole('treeitem', { name: /^fixture/ }).click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Server settings…' }).click();
  await address.fill('tester@next-fixture.invalid');
  await save.click();
  await expect.element(save).not.toBeInTheDocument();
  await page.getByRole('treeitem', { name: 'demo', exact: true }).dblClick();
  await expect.poll(fileLists).toContainEqual(['file_list', { context: 'fresh-workspace', path: '' }]);
});

for (const rename of ['settings', 'broadcast'] as const) {
  it(`rebinds a dirty editor after a server rename from ${rename}`, async () => {
    vi.mocked(attach).mockResolvedValue({ kind: 'workspace', server: server.name, path: workspace.path });
    const next = { ...server, name: 'renamed-fixture' };
    const file = entry('notes.txt', false);
    let edited = false;
    invoke.mockImplementation(async (command, args) => {
      switch (command) {
        case 'app_preferences':
          return defaultAppPreferences;
        case 'preferences':
          return { ...preferences, editor_visible: true };
        case 'catalog':
          return edited ? { ...catalog, servers: [next], workspaces: [{ ...workspace, server: next.name }] } : catalog;
        case 'host_catalog':
          return emptyHostCatalog;
        case 'update_status':
          return update;
        case 'workspace_open':
          return { ...workspace, server: edited ? next.name : server.name, id: edited ? 'fresh' : 'original' };
        case 'file_list':
          return { entries: [file], truncated: false };
        case 'file_read':
          return { path: file.path, text: 'fixture text', revision: 'before-save' };
        case 'file_context_open':
          return { ...workspace, id: 'rebound', server: next.name, kind: 'server' };
        case 'file_write':
          return 'after-save';
        case 'file_context_close':
          return;
        case 'transfer_list':
          return [];
        case 'server_authentication':
          return { password_saved: false };
        case 'server_config':
          return { saved_revision: 7, applied_revision: 7, items: [] };
        case 'server_update':
          expect(args).toMatchObject({ name: server.name, nextName: next.name });
          edited = true;
          return next;
        default:
          throw new Error('Unexpected mock bridge command: ' + command);
      }
    });
    render(<App />);
    const tree = page.getByRole('treeitem', { name: file.name, exact: true });
    await tree.click();
    const editor = page.getByRole('textbox', { name: /^Editor content/ });
    await expect.element(editor).toBeInTheDocument();
    editor.element().focus();
    await userEvent.keyboard('{End}-edited');
    await expect.element(page.getByText('Unsaved changes', { exact: true })).toBeVisible();

    if (rename === 'settings') {
      await page.getByRole('treeitem', { name: /^fixture/ }).click({ button: 'right' });
      await page.getByRole('menuitem', { name: 'Server settings…' }).click();
      await page.getByRole('textbox', { name: 'Name', exact: true }).fill(next.name);
      await page.getByRole('button', { name: 'Save settings' }).click();
    } else {
      edited = true;
      for (const event of [
        {
          kind: 'server_invalidated',
          server_id: server.id,
          server: server.name,
          next_name: next.name,
          endpoint_changed: false,
        },
        { kind: 'catalog_changed' },
      ] as const) {
        for (const listener of listeners) listener(event);
      }
      expect(invoke).not.toHaveBeenCalledWith('server_update', expect.anything());
    }

    const tab = page.getByRole('tab', { name: file.name });
    await expect.element(tab).not.toBeInTheDocument();
    await expect.element(tree).not.toBeInTheDocument();
    await expect.element(page.getByRole('treeitem', { name: /^renamed-fixture/ })).toBeVisible();
    await page.getByRole('treeitem', { name: 'demo', exact: true }).dblClick();
    await expect.element(tab).toHaveAttribute('title', `${next.name} · ${workspace.path}/${file.path}`);
    await expect
      .poll(() => invoke.mock.calls.filter(([command]) => command === 'file_list'))
      .toContainEqual(['file_list', { context: 'fresh', path: '' }]);
    await page.getByRole('button', { name: /^Save file/ }).click();
    await expect.element(page.getByText('Saved', { exact: true })).toBeVisible();
    expect(invoke).toHaveBeenCalledWith('file_context_open', {
      server: next.name,
      path: workspace.path,
      operationId: expect.any(String),
    });
    expect(invoke).toHaveBeenCalledWith('file_write', {
      context: 'rebound',
      path: file.path,
      text: 'fixture text-edited',
      revision: 'before-save',
    });
  });
}
