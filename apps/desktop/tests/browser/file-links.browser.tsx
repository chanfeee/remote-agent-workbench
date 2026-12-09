import { Tooltip } from 'radix-ui';
import { useState } from 'react';
import { beforeEach, expect, it, onTestFinished, vi } from 'vitest';
import { page } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import type { FileContext } from '../../src/bridge/files';
import { MarkdownBody } from '../../src/chat/MarkdownBody';
import type { Buffer } from '../../src/files/tabs';
import { FileLinksFixture } from '../file-links.fixture';
import { preferences } from './app-fixture';
import { fixturesCatalog } from './fixtures';
import { render } from './render';
import '../../src/styles/controls.css';
import '../../src/styles/editor.css';

vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: vi.fn(),
  listen: () => () => {},
}));
vi.mock(import('../../src/files/EditorSurface'), () => ({
  default: ({ active, onChange }: { active: Buffer; onChange: (key: string, text: string) => void }) => (
    <textarea
      aria-label="Source editor"
      value={active.text}
      onChange={(event) => onChange(active.key, event.target.value)}
    />
  ),
}));

const invoke = vi.mocked(call);
const independent: FileContext = { id: 'external-files', server: 'alpha', path: '/home/fixture', kind: 'server' };
const connectRoot = vi.fn<() => Promise<FileContext>>();

beforeEach(() => {
  connectRoot.mockReset().mockResolvedValue(independent);
  invoke.mockReset().mockImplementation(async (command, args) => {
    const input = args as { server: string; context: string; path: string };
    switch (command) {
      case 'workspace_open':
        return { id: `${input.server}:${input.path}`, server: input.server, path: input.path };
      case 'file_context_open':
        return connectRoot();
      case 'file_read':
        return { path: input.path, text: `Fixture ${input.path}`, revision: 'saved' };
      case 'file_context_close':
      case 'new_window':
        return undefined;
      default:
        throw new Error(`Unexpected fixture command: ${command}`);
    }
  });
});

function mount() {
  function Fixture() {
    const [prefs, setPrefs] = useState(preferences);
    return (
      <Tooltip.Provider>
        <FileLinksFixture
          app={{
            ready: true,
            dark: false,
            catalog: fixturesCatalog,
            refresh: vi.fn(),
            preferences: prefs,
            changePreferences: (change) =>
              setPrefs((prior) => ({ ...prior, ...(typeof change === 'function' ? change(prior) : change) })),
          }}
        />
      </Tooltip.Provider>
    );
  }
  render(<Fixture />);
  return page.getByRole('button', { name: 'Open alpha' }).click();
}

it.each(['', 'tauri://localhost', 'http://tauri.localhost'])(
  'copies a clean conversation file path (%s)',
  async (origin) => {
    const clipboard = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue(undefined);
    onTestFinished(() => {
      clipboard.mockRestore();
    });
    const href = `${origin}/home/fixture/project/%E4%B8%AD%E6%96%87%20report.md:12:3?view=source#L12`;
    const onOpenFile = vi.fn(async () => {});
    render(<MarkdownBody text={`[Report](${href})`} onOpenFile={onOpenFile} report={vi.fn()} />);
    const link = page.getByRole('link', { name: 'Report' });
    await link.click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Copy path', exact: true }).click();
    expect(clipboard).toHaveBeenCalledExactlyOnceWith('/home/fixture/project/中文 report.md');

    await link.click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Open file', exact: true }).click();
    expect(onOpenFile).toHaveBeenCalledExactlyOnceWith(href);
  },
);

it('opens a conversation link in an independent context, shares edits with explicit owners, and releases it on close', async () => {
  await mount();
  const outside = page.getByRole('link', { name: 'Outside', exact: true });
  const alternate = page.getByRole('link', { name: 'Outside with line' });
  const tab = page.getByRole('tab', { name: 'private.md' });
  const editor = page.getByRole('textbox', { name: 'Source editor' });
  await outside.click();
  await expect.element(editor).toHaveValue('Fixture private.md');
  await editor.fill('Unsaved external draft');
  await page.getByRole('link', { name: 'Relative', exact: true }).click();
  await alternate.click();
  await expect.element(tab).toHaveAttribute('aria-selected', 'true');
  await expect.element(editor).toHaveValue('Unsaved external draft');
  await page.getByRole('button', { name: 'Open sibling' }).click();
  await expect.element(tab).not.toBeInTheDocument();
  await outside.click();
  await expect.element(editor).toHaveValue('Unsaved external draft');
  expect(connectRoot).toHaveBeenCalledOnce();
  expect(invoke).toHaveBeenCalledWith('file_context_open', {
    operationId: expect.any(String),
    server: 'alpha',
    path: independent.path,
  });
  expect(
    invoke.mock.calls.filter(
      ([command, args]) => command === 'file_read' && args && 'path' in args && args.path === 'private.md',
    ),
  ).toEqual([['file_read', { context: independent.id, path: 'private.md' }]]);
  await page.getByRole('button', { name: 'Close private.md' }).click();
  await expect.poll(() => invoke.mock.calls.at(-1)).toEqual(['file_context_close', { id: independent.id }]);
  await page.getByRole('button', { name: 'Open alpha' }).click();
  await expect.element(tab).not.toBeInTheDocument();
});

it('rejects directory and unsupported links and releases an external connection that resolves after navigation', async () => {
  let finish!: (context: FileContext) => void;
  connectRoot.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  await mount();
  const message = page.getByRole('status').filter({ hasText: 'This link points to' });
  await page.getByRole('link', { name: 'Root directory' }).click();
  await expect.element(message).toHaveTextContent('This link points to a directory, not a file.');
  await page.getByRole('link', { name: 'Workspace directory' }).click();
  await expect.element(message).toHaveTextContent('This link points to the workspace directory, not a file.');
  for (const name of ['Local URL', 'Script URL', 'Other Tauri'])
    await expect.element(page.getByRole('link', { name })).not.toBeInTheDocument();
  expect(connectRoot).not.toHaveBeenCalled();
  await page.getByRole('link', { name: 'Outside', exact: true }).click();
  await expect.poll(() => connectRoot.mock.calls.length).toBe(1);
  await page.getByRole('button', { name: 'Open sibling' }).click();
  await expect.element(page.getByRole('status').filter({ hasText: /^sibling$/ })).toBeVisible();
  finish(independent);
  await expect.poll(() => invoke.mock.calls.at(-1)).toEqual(['file_context_close', { id: independent.id }]);
  expect(invoke.mock.calls.some(([command]) => command === 'file_read')).toBe(false);
  await page.getByRole('button', { name: 'Open alpha' }).click();
  await expect.element(page.getByRole('tab', { name: 'private.md' })).not.toBeInTheDocument();
});

it('hands an external tab off with its independent root and unsaved text', async () => {
  await mount();
  await page.getByRole('link', { name: 'Outside', exact: true }).click();
  const editor = page.getByRole('textbox', { name: 'Source editor' });
  await editor.fill('Window draft');
  await page.getByRole('button', { name: 'Move to New Window' }).click();
  expect(invoke).toHaveBeenCalledWith('new_window', {
    target: {
      kind: 'file',
      context: independent.id,
      transfer: expect.any(String),
      document: expect.objectContaining({
        server: 'alpha',
        root: independent.path,
        path: 'private.md',
        text: 'Window draft',
        original: 'Fixture private.md',
      }),
    },
  });
  await expect.poll(() => invoke.mock.calls.at(-1)).toEqual(['file_context_close', { id: independent.id }]);
});
