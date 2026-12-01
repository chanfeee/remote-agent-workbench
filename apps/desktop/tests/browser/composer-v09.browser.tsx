import { Tooltip } from 'radix-ui';
import { useState } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import type { SessionAction } from '../../src/bridge/session';
import type { Model } from '../../src/bridge/types';
import { Composer } from '../../src/chat/composer/Composer';
import { settings } from './app-fixture';
import { server } from './fixtures';
import { render } from './render';
import '../../src/styles/composer.css';

vi.mock(import('../../src/bridge/client'), async (original) => ({ ...(await original()), call: vi.fn() }));
const invoke = vi.mocked(call);
const context = 'composer-fixture';
const paths = ['src/main.ts', 'src/helpers.ts'];
const attachment = '.remote-codex/attachments/1-12345678-1234-1234-1234-123456789abc-fixture.png';

beforeEach(() => {
  invoke.mockReset().mockImplementation((command) => {
    if (command === 'composer_catalog') return Promise.resolve({ items: [], warnings: [] }) as never;
    if (command === 'composer_prompts') return Promise.resolve([]) as never;
    return Promise.resolve(undefined) as never;
  });
});
afterEach(() => vi.useRealTimers());

function mountComposer(models: Model[] = []) {
  const action = vi.fn<(action: SessionAction) => Promise<void>>().mockResolvedValue(undefined);
  function Fixture() {
    const [draft, setDraft] = useState('');
    return (
      <Tooltip.Provider>
        <Composer
          chat={{
            server: server.name,
            goal: null,
            turn: null,
            ready: true,
            models,
            composerMode: 'code',
            draft,
            settings: { ...settings, model: models[0]?.id ?? settings.model, service_tier: null },
          }}
          fileContext={context}
          setDraft={setDraft}
          setComposerMode={vi.fn()}
          onAction={action}
          onStatus={vi.fn()}
        />
      </Tooltip.Provider>
    );
  }
  render(
    <div style={{ paddingTop: 160, maxWidth: 360, display: 'flex' }}>
      <Fixture />
    </div>,
  );
  return { action, input: page.getByRole('textbox', { name: 'Message Codex' }) };
}

function pngFile() {
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = 2;
  const bytes = Uint8Array.from(atob(canvas.toDataURL('image/png').split(',')[1]), (char) => char.charCodeAt(0));
  return { bytes, file: new File([bytes], 'fixture.png', { type: 'image/png' }) };
}

it('finds workspace paths with @ and handles selection by Enter and Tab and dismissal by Escape', async () => {
  invoke.mockResolvedValue({ paths, next_cursor: null, truncated: false });
  const { action, input } = mountComposer();
  const list = page.getByRole('listbox', { name: 'Workspace files' });
  const first = list.getByRole('option', { name: paths[0], exact: false });
  const second = list.getByRole('option', { name: paths[1], exact: false });

  await input.click();
  await userEvent.keyboard('@src');
  await expect.element(first).toHaveAttribute('aria-selected', 'true');
  expect(invoke).toHaveBeenCalledWith('file_find', { context, query: 'src', limit: 12 });
  await userEvent.keyboard('{ArrowDown}');
  await expect.element(second).toHaveAttribute('aria-selected', 'true');
  await userEvent.keyboard('{Enter}');
  await expect.element(input).toHaveValue('@src/helpers.ts ');
  await expect.element(list).not.toBeInTheDocument();

  await input.fill('Review @src');
  await expect.element(first).toHaveAttribute('aria-selected', 'true');
  await userEvent.keyboard('{Tab}');
  await expect.element(input).toHaveValue('Review @src/main.ts ');
  await expect.element(input).toHaveFocus();

  await input.fill('Compare @src');
  await expect.element(list).toBeVisible();
  await userEvent.keyboard('{Escape}');
  await expect.element(list).not.toBeInTheDocument();
  await expect.element(input).toHaveValue('Compare @src');
  expect(action).not.toHaveBeenCalled();
});

it('suppresses file lookup during IME composition and resumes it when composition ends', async () => {
  invoke.mockResolvedValue({ paths, next_cursor: null, truncated: false });
  const { input, action } = mountComposer();
  await input.click();
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
  const element = input.element();
  element.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
  await input.fill('@src');
  await expect.element(input).toHaveValue('@src');
  await vi.advanceTimersByTimeAsync(150);
  const list = page.getByRole('listbox', { name: 'Workspace files' });
  await expect.element(list).not.toBeInTheDocument();
  expect(invoke).not.toHaveBeenCalled();

  vi.useRealTimers();
  element.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true, data: '@src' }));
  await expect.element(list.getByRole('option', { name: paths[0], exact: false })).toBeVisible();
  expect(invoke).toHaveBeenCalledWith('file_find', { context, query: 'src', limit: 12 });
  expect(action).not.toHaveBeenCalled();
});

it('uploads a pasted PNG, removes the attachment chip, and submits the workspace reference', async () => {
  invoke.mockResolvedValue([attachment]);
  const { input, action } = mountComposer();
  const { bytes, file } = pngFile();
  const paste = () => {
    const clipboardData = new DataTransfer();
    clipboardData.items.add(file);
    input.element().dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData }));
  };
  await input.fill('Review the image');
  paste();
  const chip = page.getByText(file.name, { exact: true });
  await expect.element(chip).toBeVisible();
  expect(invoke).toHaveBeenCalledExactlyOnceWith('file_upload_attachment', {
    context,
    input: { kind: 'image', name: file.name, bytes: Array.from(bytes) },
  });
  await page.getByRole('button', { name: 'Remove attached image' }).click();
  await expect.element(chip).not.toBeInTheDocument();

  paste();
  await expect.element(chip).toBeVisible();
  await page.getByRole('button', { name: 'Send message' }).click();
  expect(action).toHaveBeenCalledExactlyOnceWith({ action: 'submit', text: `Review the image\n\n@${attachment}` });
  await expect.element(chip).not.toBeInTheDocument();
});

it('keeps a typed host command in the draft when no companion offers it', async () => {
  const { action, input } = mountComposer();
  await input.fill('/cloud');
  await page.getByRole('button', { name: 'Send message' }).click();
  await expect.element(page.getByRole('alert')).toHaveTextContent('The /cloud command is unavailable in this chat.');
  await expect.element(input).toHaveValue('/cloud');
  expect(action).not.toHaveBeenCalled();
});

it('blocks a typed custom prompt while its catalog has not loaded', async () => {
  let finishCatalog: ((items: never[]) => void) | undefined;
  invoke.mockImplementation((command) => {
    if (command === 'composer_catalog') return Promise.resolve({ items: [], warnings: [] }) as never;
    if (command === 'composer_prompts') return new Promise((resolve) => (finishCatalog = resolve)) as never;
    return Promise.resolve(undefined) as never;
  });
  const { action, input } = mountComposer();
  await input.fill('/prompts:foo');
  await expect.poll(() => invoke.mock.calls.some(([command]) => command === 'composer_prompts')).toBe(true);
  await page.getByRole('button', { name: 'Send message' }).click();
  await expect.element(page.getByRole('alert')).toHaveTextContent('Custom prompts are still loading.');
  expect(action).not.toHaveBeenCalled();

  finishCatalog?.([]);
  await page.getByRole('button', { name: 'Send message' }).click();
  await expect.element(page.getByRole('alert')).toHaveTextContent('This custom prompt is no longer available.');
  expect(action).not.toHaveBeenCalled();
});

it('refreshes the prompt catalog before expansion so a removed prompt is never sent as chat text', async () => {
  let catalogReads = 0;
  invoke.mockImplementation((command) => {
    if (command === 'composer_catalog') return Promise.resolve({ items: [], warnings: [] }) as never;
    if (command === 'composer_prompts') {
      catalogReads++;
      return Promise.resolve(
        catalogReads === 1 ? [{ name: 'foo', description: 'Fixture prompt', hint: '', body: 'Review $ARGUMENTS' }] : [],
      ) as never;
    }
    return Promise.resolve(undefined) as never;
  });
  const { action, input } = mountComposer();
  await input.fill('/prompts:foo');
  await expect
    .element(page.getByRole('listbox', { name: 'Commands' }).getByRole('option', { name: /prompts:foo/u }))
    .toBeVisible();
  await input.fill('/prompts:foo explain the changes');
  await page.getByRole('button', { name: 'Send message' }).click();
  await expect.element(page.getByRole('alert')).toHaveTextContent('This custom prompt is no longer available.');
  expect(catalogReads).toBe(2);
  expect(action).not.toHaveBeenCalled();
});

const fastModel = (tiers: Model['service_tiers'], defaultTier: string | null): Model => ({
  id: 'fixture-model',
  name: 'Fixture model',
  description: '',
  efforts: ['medium'],
  default_effort: 'medium',
  default_service_tier: defaultTier,
  service_tiers: tiers,
});

it('turns Fast off to an available non-Fast tier when the native default is Fast', async () => {
  const model = fastModel(
    [
      { id: 'fast-native', name: 'Fast', description: '' },
      { id: 'standard', name: 'Standard', description: '' },
    ],
    'fast-native',
  );
  const { action, input } = mountComposer([model]);
  await input.fill('/fast');
  await page
    .getByRole('listbox', { name: 'Commands' })
    .getByRole('option', { name: /\/fast/u })
    .click();
  expect(action).toHaveBeenCalledExactlyOnceWith({ action: 'settings', settings: { service_tier: 'standard' } });
});

it('reports when the model has no non-Fast tier to switch to', async () => {
  const model = fastModel([{ id: 'fast-native', name: 'Fast', description: '' }], 'fast-native');
  const { action, input } = mountComposer([model]);
  await input.fill('/fast');
  await page
    .getByRole('listbox', { name: 'Commands' })
    .getByRole('option', { name: /\/fast/u })
    .click();
  await expect.element(page.getByRole('alert')).toHaveTextContent('This model only offers the Fast service tier.');
  expect(action).not.toHaveBeenCalled();
});

it.each([
  [
    'unsupported file',
    () => new File(['fixture'], 'fixture.txt', { type: 'text/plain' }),
    'Choose a PNG, JPEG, WebP, or GIF image.',
  ],
  [
    'oversized image',
    () => new File([new Uint8Array(4 * 1024 * 1024 + 1)], 'large.png', { type: 'image/png' }),
    'Images must be 4 MiB or smaller.',
  ],
])('rejects a mixed drop with an %s before uploading its valid PNG', async (_, invalidFile, message) => {
  const { input } = mountComposer();
  await expect.element(input).toBeVisible();
  const dataTransfer = new DataTransfer();
  const { file } = pngFile();
  dataTransfer.items.add(file);
  dataTransfer.items.add(invalidFile());
  input.element().dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer }));
  await expect.element(page.getByRole('alert')).toHaveTextContent(message);
  expect(invoke).not.toHaveBeenCalled();
  await expect.element(page.getByRole('button', { name: 'Remove attached image' })).not.toBeInTheDocument();
});
