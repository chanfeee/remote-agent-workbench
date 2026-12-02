import { Tooltip } from 'radix-ui';
import { beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { openLink } from '../../src/bridge/client';
import type { AccountUsage } from '../../src/bridge/session';
import type { AppEvent, ExtensionCatalog, McpConfig, NativeStatus, Preferences } from '../../src/bridge/types';
import { CodexSettings } from '../../src/settings/CodexSettings';
import { ExtensionsSettings } from '../../src/settings/ExtensionsSettings';
import { ServerAuthentication } from '../../src/settings/ServerAuthentication';
import { ServerDialog } from '../../src/settings/ServerDialog';
import { SettingsDialog } from '../../src/settings/SettingsDialog';
import { AccountUsagePanel } from '../../src/usage/AccountUsagePanel';
import { invalidateNativeUsage, refreshNativeStatus } from '../../src/usage/native';
import { fixturesCatalog, server } from './fixtures';
import { render } from './render';

const invoke = vi.hoisted(() => vi.fn());
const listeners = vi.hoisted(() => new Set<(event: AppEvent) => unknown>());
vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: invoke,
  listen: (listener: (event: AppEvent) => unknown) => {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  },
  openLink: vi.fn().mockResolvedValue(undefined),
}));
vi.mock(import('../../src/bridge/platform'), async (original) => {
  const platform = vi.spyOn(navigator, 'platform', 'get').mockReturnValue('Win32');
  try {
    return await original();
  } finally {
    platform.mockRestore();
  }
});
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
const signedIn: NativeStatus = {
  ...native,
  account: { logged_in: true, email: 'fixture@example.invalid', plan: 'plus' },
};
const signedOutUsage: AccountUsage = { account_id: null, availability: 'signed_out', limits: [] };
const availableUsage: AccountUsage = {
  account_id: 'fixture',
  availability: 'available',
  limits: [
    {
      id: 'short',
      name: 'Fixture limit',
      is_default: true,
      primary: { used_percent: 25, window_minutes: 300, resets_at: null },
      secondary: null,
    },
  ],
};
function mockCodex() {
  const login = { id: 'fixture-login', url: 'https://example.invalid/fixture-login' };
  const fixture = {
    status: vi.fn<() => NativeStatus | Promise<NativeStatus>>(() => native),
    usage: signedOutUsage,
    login,
  };
  invoke.mockImplementation(async (name, args) => {
    if (name === 'native_status') return fixture.status();
    if (name === 'native_usage') return fixture.usage;
    if (name === 'native_select') return { ...native, program: args?.path };
    if (name === 'native_login') return args?.cancelId ? null : login;
    throw new Error('Unexpected mock command: ' + name);
  });
  return fixture;
}
function mountCodex() {
  const change = vi.fn();
  render(
    <Tooltip.Provider>
      <CodexSettings preferences={preferences} onPreferences={change} />
    </Tooltip.Provider>,
  );
  return change;
}

const signIn = () => page.getByRole('button', { name: 'Sign in with ChatGPT', exact: true });
const usageSignIn = () => page.getByText('Sign in with ChatGPT to view your usage limits.', { exact: true });

it('shows an existing account and treats conflicting signed-out usage as unavailable', async () => {
  const fixture = mockCodex();
  let resolveStatus!: (status: NativeStatus) => void;
  fixture.status.mockReturnValue(new Promise((resolve) => (resolveStatus = resolve)));
  mountCodex();
  const usageCalls = () => invoke.mock.calls.filter(([name]) => name === 'native_usage').length;
  await expect.poll(usageCalls).toBe(1);
  await expect.element(signIn()).not.toBeInTheDocument();
  resolveStatus(signedIn);
  await expect.element(page.getByText('fixture@example.invalid', { exact: true })).toBeVisible();
  await expect.element(page.getByText('plus', { exact: true })).toBeVisible();
  await expect.element(signIn()).not.toBeInTheDocument();
  await expect.poll(usageCalls).toBe(2);
  await expect
    .element(page.getByText('Usage limits are unavailable for this account or provider.', { exact: true }))
    .toBeVisible();
  await expect.element(usageSignIn()).not.toBeInTheDocument();
  fixture.usage = availableUsage;
  await page.getByRole('button', { name: 'Refresh status' }).click();
  await expect.element(page.getByText('75% left', { exact: true })).toBeVisible();
  await expect.poll(usageCalls).toBe(3);
});

it('validates and applies a custom Codex installation path', async () => {
  mockCodex();
  const change = mountCodex();
  await expect.element(page.getByText('Not signed in', { exact: true })).toBeVisible();
  await page.getByText('Codex executable', { exact: true }).click();
  const path = page.getByRole('textbox', { name: 'Absolute local path' });
  const apply = page.getByRole('button', { name: 'Use this installation' });
  await path.fill('relative/bin/codex');
  await expect.element(apply).toBeDisabled();
  await path.fill('/fixture/other/codex');
  await expect.element(apply).toBeEnabled();
  await path.fill('C:codex.exe');
  await expect.element(apply).toBeDisabled();
  await path.fill('C:\\Users\\me\\codex.exe');
  await apply.click();
  await expect.poll(() => change.mock.calls.length).toBe(1);
  expect(invoke).toHaveBeenCalledWith('native_select', { path: 'C:\\Users\\me\\codex.exe' });
  expect(change).toHaveBeenCalledExactlyOnceWith({ codex_program: 'C:\\Users\\me\\codex.exe' });
});

it('opens the mock login URL and cancels that exact login request', async () => {
  const { login } = mockCodex();
  mountCodex();
  await signIn().click();
  const cancel = page.getByRole('button', { name: 'Cancel sign-in' });
  await expect.element(cancel).toBeVisible();
  expect(openLink).toHaveBeenCalledExactlyOnceWith(login.url);
  await cancel.click();
  await expect.element(cancel).not.toBeInTheDocument();
  expect(invoke).toHaveBeenCalledWith('native_login', { cancelId: login.id });
});

it('preserves pending login across tabs and reconciles completion ahead of an older status read', async () => {
  const fixture = mockCodex();
  const settings = mountSettings();
  const codex = settings.getByRole('button', { name: 'Codex', exact: true });
  const general = settings.getByRole('button', { name: 'General', exact: true });
  const waiting = settings.getByText(/^Complete sign-in in your browser\./);
  const cancel = settings.getByRole('button', { name: 'Cancel sign-in' });
  await codex.click();
  await expect.element(usageSignIn()).toBeVisible();
  await signIn().click();
  await expect.element(waiting).toBeVisible();
  await expect.element(signIn()).not.toBeInTheDocument();
  await general.click();
  await expect.element(waiting).not.toBeInTheDocument();
  await codex.click();
  await expect.element(waiting).toBeVisible();
  await expect.element(cancel).toBeVisible();

  let resolveOldStatus!: (status: NativeStatus) => void;
  const oldStatus = new Promise<NativeStatus>((resolve) => (resolveOldStatus = resolve));
  fixture.status.mockReturnValue(oldStatus);
  const refresh = settings.getByRole('button', { name: 'Refresh status' });
  await refresh.click();
  await expect.element(refresh).toHaveAttribute('aria-busy', 'true');
  await general.click();
  fixture.status.mockReturnValue(signedIn);
  fixture.usage = availableUsage;
  const usageCalls = () => invoke.mock.calls.filter(([name]) => name === 'native_usage').length;
  const previousUsageCalls = usageCalls();
  for (const listener of listeners) void listener({ kind: 'native_account_changed' });
  await expect.poll(usageCalls).toBe(previousUsageCalls + 1);
  await codex.click();
  await expect.element(settings.getByText('fixture@example.invalid', { exact: true })).toBeVisible();
  await expect.element(refresh).toHaveAttribute('aria-busy', 'false');
  resolveOldStatus(native);
  await oldStatus;
  await expect.element(settings.getByText('75% left', { exact: true })).toBeVisible();
  await expect.element(settings.getByText('fixture@example.invalid', { exact: true })).toBeVisible();
  await expect.element(waiting).not.toBeInTheDocument();
  await expect.element(cancel).not.toBeInTheDocument();
  await expect.element(signIn()).not.toBeInTheDocument();
  await expect.element(usageSignIn()).not.toBeInTheDocument();
});

it('keeps local SSH guidance visible after forgetting a saved password', async () => {
  invoke.mockResolvedValueOnce({ password_saved: true }).mockResolvedValueOnce({ password_saved: false });
  render(<ServerAuthentication name={server.name} target="user@fixture-alias" mode="unix" />);
  const disclosure = page.getByText('SSH authentication', { exact: true });
  await disclosure.click();
  await expect.element(page.getByRole('textbox', { name: /^SSH key/ })).not.toBeInTheDocument();
  await expect.element(page.getByRole('button', { name: 'Verify and save key' })).not.toBeInTheDocument();
  await page.getByRole('button', { name: 'Forget saved password' }).click();
  await expect.element(disclosure).not.toBeInTheDocument();
  await expect.element(page.getByText('SSH target · user@fixture-alias')).toBeVisible();
  await expect.element(page.getByText('Run kinit locally to obtain or renew a Kerberos ticket.')).toBeVisible();
  expect(invoke.mock.calls.map(([, args]) => args?.change)).toEqual([null, { action: 'forget_password' }]);
});

it('passes the Windows OpenSSH opt-in when adding a server', async () => {
  const platform = vi.spyOn(navigator, 'platform', 'get').mockReturnValue('Win32');
  try {
    invoke.mockResolvedValue(undefined);
    const onSaved = vi.fn();
    render(<ServerDialog server={null} onClose={vi.fn()} onSaved={onSaved} />);
    await page.getByRole('textbox', { name: 'Name', exact: true }).fill('Kerberos');
    await page.getByRole('textbox', { name: /^SSH address/ }).fill('kerberos-alias');
    const transport = page.getByRole('combobox', { name: 'Windows SSH transport' });
    await expect.element(transport).toHaveValue('native');
    await transport.selectOptions('openssh');
    await expect.element(page.getByText('SSH target · kerberos-alias')).toBeVisible();
    await expect.element(page.getByText(/^Windows OpenSSH uses batch mode/)).toBeVisible();
    await page.getByRole('button', { name: 'Add server', exact: true }).click();
    await expect.poll(() => onSaved.mock.calls.length).toBe(1);
    expect(invoke).toHaveBeenCalledWith(
      'server_save',
      expect.objectContaining({
        input: expect.objectContaining({
          address: 'kerberos-alias',
          settings: expect.arrayContaining([['ssh.windows_transport', 'openssh']]),
        }),
      }),
    );
  } finally {
    platform.mockRestore();
  }
});

it('refreshes mocked native usage limits and retains the last result on error', async () => {
  mockCodex();
  await refreshNativeStatus();
  invalidateNativeUsage();
  const usage = vi
    .fn()
    .mockResolvedValueOnce(signedOutUsage)
    .mockResolvedValueOnce(availableUsage)
    .mockRejectedValueOnce(new Error('Fixture limit endpoint unavailable'));
  invoke.mockImplementation((name) => (name === 'native_status' ? Promise.resolve(native) : usage()));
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
  expect(usage).toHaveBeenCalledTimes(3);
});
