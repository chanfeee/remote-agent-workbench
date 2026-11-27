import { Tooltip } from 'radix-ui';
import { beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { openLink } from '../../src/bridge/client';
import type { ExtensionCatalog, McpConfig, NativeStatus, Preferences } from '../../src/bridge/types';
import { CodexSettings } from '../../src/settings/CodexSettings';
import { ExtensionsSettings } from '../../src/settings/ExtensionsSettings';
import { ServerAuthentication } from '../../src/settings/ServerAuthentication';
import { SettingsDialog } from '../../src/settings/SettingsDialog';
import { AccountUsagePanel } from '../../src/usage/AccountUsagePanel';
import { invalidateNativeUsage } from '../../src/usage/native';
import { fixturesCatalog, server } from './fixtures';
import { render } from './render';

const invoke = vi.hoisted(() => vi.fn());
vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: invoke,
  openLink: vi.fn().mockResolvedValue(undefined),
}));
const preferences: Preferences = {
  sidebar_width: 240,
  editor_width: 420,
  terminal_height: 240,
  tree_split: 0.6,
  codex_program: null,
  selected_workspace: null,
  sidebar_visible: true,
  editor_visible: false,
  terminal_visible: false,
  conversation_header_collapsed: false,
  workspaces_collapsed: false,
  files_collapsed: false,
  collapsed_nodes: [],
  pinned_sessions: [],
};
const extensions: ExtensionCatalog = {
  local: {
    mcp: [{ id: 'mcp-one', name: 'Fixture MCP', enabled_in_codex: true }],
    skills: [{ id: 'disabled', name: 'Unavailable skill', enabled_in_codex: false }],
    selection: { disabled_mcp: [], disabled_skills: [] },
  },
  mcp: [{ name: 'Fixture MCP', source: 'local', enabled: true, path: null, description: null }],
  skills: [{ name: 'Unavailable skill', source: 'local', enabled: false, path: 'disabled', description: null }],
  rules: {
    global: { mcp: {}, skills: {} },
    server: { mcp: {}, skills: {} },
    workspace: { mcp: {}, skills: {} },
  },
  warnings: [],
};
beforeEach(() => {
  invoke.mockReset();
  vi.mocked(openLink).mockClear();
  invalidateNativeUsage();
});

function mountSettings(onClose = vi.fn()) {
  render(
    <Tooltip.Provider>
      <SettingsDialog
        preferences={preferences}
        onPreferences={vi.fn()}
        onClose={onClose}
        catalog={{
          ...fixturesCatalog,
          servers: [server],
          workspaces: [{ server: server.name, server_id: server.id, path: '/project', used_at: 1 }],
        }}
        server={null}
        workspace={null}
        session={null}
      />
    </Tooltip.Provider>,
  );
  return page.getByRole('dialog', { name: 'Settings', exact: true });
}

it('guards section changes when extension routing is unsaved', async () => {
  invoke.mockResolvedValueOnce(extensions);
  const settings = mountSettings();
  await settings.getByRole('button', { name: 'Extensions' }).click();
  const route = settings.getByRole('combobox', { name: 'MCP servers routing for Fixture MCP' });
  await route.click();
  await page.getByRole('option', { name: 'Off' }).click();
  await settings.getByRole('button', { name: 'General' }).click();
  const discard = page.getByRole('dialog', { name: 'Discard extension changes?' });
  await discard.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(route).toHaveTextContent('Off');
  await settings.getByRole('button', { name: 'General' }).click();
  await discard.getByRole('button', { name: 'Discard changes' }).click();
  await expect.element(settings.getByRole('button', { name: 'General' })).toHaveAttribute('aria-current', 'page');
  expect(invoke.mock.calls.some(([name]) => name === 'save_extension_routes')).toBe(false);
});

it('keeps failed extension selections editable and marks a successful retry as saved', async () => {
  invoke
    .mockResolvedValueOnce(extensions)
    .mockRejectedValueOnce(new Error('Fixture write rejected'))
    .mockResolvedValueOnce(undefined);
  render(<ExtensionsSettings server={null} workspace={null} onDirty={vi.fn()} onBusy={vi.fn()} />);
  const save = page.getByRole('button', { name: 'Save extension settings' });
  await expect.element(save).toBeDisabled();
  await page.getByText('Local Codex preferences', { exact: true }).click();
  await expect.element(page.getByRole('checkbox', { name: /^Unavailable skill/ })).toBeDisabled();
  const mcp = page.getByRole('checkbox', { name: 'Fixture MCP' });
  await mcp.click();
  await save.click();
  await expect.element(page.getByRole('alert')).toHaveTextContent('Fixture write rejected');
  await expect.element(mcp).not.toBeChecked();
  await save.click();
  await expect.element(save).toBeDisabled();
  expect(invoke.mock.calls.filter(([name]) => name === 'save_local_extensions')).toEqual([
    ['save_local_extensions', { selection: { disabled_mcp: ['mcp-one'], disabled_skills: [] } }],
    ['save_local_extensions', { selection: { disabled_mcp: ['mcp-one'], disabled_skills: [] } }],
  ]);
});

it('opens a selected MCP workspace and saves its edited HTTP definition with the loaded revision', async () => {
  const config: McpConfig = { servers: [], revision: 'fixture-rev' };
  const definition = 'url = "https://example.invalid/sse"\nrequired = false\n';
  invoke
    .mockResolvedValueOnce({ id: 'workspace-fixture', server: server.name, path: '/project' })
    .mockResolvedValueOnce(config)
    .mockResolvedValueOnce({ revision: 'fixture-rev-2', servers: [{ name: 'test', definition }] });
  const settings = mountSettings();
  await settings.getByRole('button', { name: 'MCP', exact: true }).click();
  await settings.getByRole('combobox', { name: 'MCP workspace' }).click();
  await page.getByRole('option', { name: 'fixture · /project' }).click();
  await settings.getByRole('button', { name: 'Add HTTP/SSE', exact: true }).click();
  await settings.getByRole('textbox', { name: 'Name', exact: true }).fill('test');
  await settings.getByRole('textbox', { name: 'Stdio or HTTP/SSE configuration · TOML' }).fill(definition);
  const save = settings.getByRole('button', { name: 'Save configuration' });
  await save.click();
  await expect.element(save).toBeDisabled();
  expect(invoke).toHaveBeenCalledWith('workspace_open', {
    server: server.name,
    path: '/project',
    operationId: expect.any(String),
  });
  expect(invoke).toHaveBeenCalledWith('project_mcp', {
    workspace: 'workspace-fixture',
    revision: 'fixture-rev',
    servers: [{ name: 'test', definition }],
  });
  await settings.getByRole('button', { name: 'Remove MCP server' }).click();
  await expect.element(save).toBeEnabled();
});

const native: NativeStatus = {
  version: 'fixture',
  program: '/fixture/codex',
  account: { logged_in: false, email: null, plan: null },
};
function prepareCodex() {
  const login = { id: 'fixture-login', url: 'https://example.invalid/fixture-login' };
  invoke.mockImplementation(async (name, args) => {
    if (name === 'native_status') return native;
    if (name === 'native_usage') return null;
    if (name === 'native_select') return { ...native, program: args?.path };
    if (name === 'native_login') return args?.cancelId ? null : login;
    throw new Error('Unexpected mock command: ' + name);
  });
  const change = vi.fn();
  render(
    <Tooltip.Provider>
      <CodexSettings preferences={preferences} onPreferences={change} />
    </Tooltip.Provider>,
  );
  return { change, login };
}

it('validates and applies a custom Codex installation path', async () => {
  const { change } = prepareCodex();
  await expect.element(page.getByText('Not signed in', { exact: true })).toBeVisible();
  await page.getByText('Codex executable', { exact: true }).click();
  const path = page.getByRole('textbox', { name: 'Absolute local path' });
  const apply = page.getByRole('button', { name: 'Use this installation' });
  await path.fill('relative/bin/codex');
  await expect.element(apply).toBeDisabled();
  await path.fill('/fixture/other/codex');
  await apply.click();
  await expect.poll(() => change.mock.calls.length).toBe(1);
  expect(invoke).toHaveBeenCalledWith('native_select', { path: '/fixture/other/codex' });
  expect(change).toHaveBeenCalledExactlyOnceWith({ codex_program: '/fixture/other/codex' });
});

it('opens the mock login URL and cancels that exact login request', async () => {
  const { login } = prepareCodex();
  await page.getByRole('button', { name: 'Sign in with ChatGPT' }).click();
  const cancel = page.getByRole('button', { name: 'Cancel sign-in' });
  await expect.element(cancel).toBeVisible();
  expect(openLink).toHaveBeenCalledExactlyOnceWith(login.url);
  await cancel.click();
  await expect.element(cancel).not.toBeInTheDocument();
  expect(invoke).toHaveBeenCalledWith('native_login', { cancelId: login.id });
});

it('verifies and forgets fixture SSH credentials through separate bridge requests', async () => {
  invoke
    .mockResolvedValueOnce({ identity: null, password_saved: false })
    .mockResolvedValueOnce({ identity: '/fixture/id', password_saved: false })
    .mockResolvedValueOnce({ identity: '/fixture/id', password_saved: true })
    .mockResolvedValueOnce({ identity: '/fixture/id', password_saved: false });
  render(<ServerAuthentication name={server.name} />);
  await page.getByText('SSH authentication', { exact: true }).click();
  await page.getByRole('textbox', { name: /^SSH key/ }).fill('/fixture/id');
  await page.getByRole('button', { name: 'Verify and save key' }).click();
  await page.getByLabelText('Save a password').fill('fixture-password');
  await page.getByRole('button', { name: 'Verify and save password' }).click();
  const forget = page.getByRole('button', { name: 'Forget saved password' });
  await forget.click();
  await expect.element(forget).not.toBeInTheDocument();
  expect(invoke.mock.calls.map(([, args]) => args?.change)).toEqual([
    null,
    { action: 'identity', path: '/fixture/id' },
    { action: 'password', value: 'fixture-password' },
    { action: 'forget_password' },
  ]);
});

it('refreshes mocked native usage limits and retains the last result on error', async () => {
  invoke
    .mockResolvedValueOnce({
      account_id: null,
      availability: 'signed_out',
      limits: [],
    })
    .mockResolvedValueOnce({
      account_id: 'fixture',
      availability: 'available',
      limits: [
        {
          id: 'short',
          name: 'Fixture limit',
          is_default: true,
          primary: {
            used_percent: 25,
            window_minutes: 300,
            resets_at: null,
          },
          secondary: null,
        },
      ],
    })
    .mockRejectedValueOnce(new Error('Fixture limit endpoint unavailable'));
  render(
    <Tooltip.Provider>
      <AccountUsagePanel />
    </Tooltip.Provider>,
  );
  await expect
    .element(page.getByText('Sign in with ChatGPT to view your usage limits.', { exact: true }))
    .toBeVisible();
  const refresh = page.getByRole('button', { name: 'Refresh usage limits' });
  await refresh.click();
  await expect.element(page.getByText('75% left', { exact: true })).toBeVisible();
  await refresh.click();
  await expect
    .element(page.getByText('Could not refresh usage. Fixture limit endpoint unavailable', { exact: true }))
    .toBeVisible();
  await expect.element(page.getByText('75% left', { exact: true })).toBeVisible();
  expect(invoke.mock.calls).toEqual([['native_usage'], ['native_usage'], ['native_usage']]);
});
