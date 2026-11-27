import { Tooltip } from 'radix-ui';
import { useState, useSyncExternalStore } from 'react';
import { beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { ContentWindow } from '../../src/app/ContentWindow';
import { call } from '../../src/bridge/client';
import type { FileDocument } from '../../src/bridge/editor';
import type { FileContext } from '../../src/bridge/files';
import { EditorHeader } from '../../src/files/EditorHeader';
import { FileTabs } from '../../src/files/tabs';
import { useFileWindows } from '../../src/files/useFileWindows';
import { render } from './render';
import '../../src/styles/controls.css';
import '../../src/styles/editor.css';

vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: vi.fn(),
  listen: () => () => {},
}));

const invoke = vi.mocked(call);
const context: FileContext = { id: 'file-context', server: 'fixture', path: '/project', kind: 'server' };
const document = {
  kind: 'text',
  server: context.server,
  root: context.path,
  path: 'handoff.md',
  mode: 'preview',
  text: '# Unsaved handoff fixture',
  original: '# Saved fixture',
  revision: 'handoff-revision',
} satisfies FileDocument;

beforeEach(() => {
  invoke.mockReset();
});

function mountSource() {
  const report = vi.fn();
  function Source() {
    const [store] = useState(() => {
      const files = new FileTabs(vi.fn());
      files.adopt(context.id, document);
      return files;
    });
    const tabs = useSyncExternalStore(store.subscribe, store.snapshot);
    const { moveWindow, cancelTransfers } = useFileWindows(store);
    return (
      <Tooltip.Provider>
        <EditorHeader
          tabs={tabs}
          active={tabs[0]}
          diff={null}
          onSelect={vi.fn()}
          onClose={store.close}
          onSave={vi.fn()}
          onHide={vi.fn()}
          onCloseDiff={vi.fn()}
          onWindow={(key) => void moveWindow(key).catch(report)}
        />
        <button onClick={() => void cancelTransfers().catch(report)}>Cancel handoff</button>
      </Tooltip.Provider>
    );
  }
  render(<Source />);
  return report;
}

it('locks the source tab during handoff and closes it only after the target acknowledges the unsaved document', async () => {
  let acknowledge!: (label: string) => void;
  invoke.mockReturnValueOnce(
    new Promise<string>((resolve) => {
      acknowledge = resolve;
    }),
  );
  const report = mountSource();
  const tab = page.getByRole('tab', { name: 'handoff.md' });
  const move = page.getByRole('button', { name: 'Move to New Window' });
  await move.click();
  await expect.element(tab).toBeVisible();
  await expect.element(move).toBeDisabled();
  await expect.element(page.getByRole('button', { name: 'Close handoff.md' })).toBeDisabled();
  expect(invoke).toHaveBeenCalledExactlyOnceWith('new_window', {
    target: { kind: 'file', context: context.id, transfer: expect.any(String), document },
  });
  acknowledge('content-window-fixture');
  await expect.element(tab).not.toBeInTheDocument();
  expect(report).not.toHaveBeenCalled();
});

it('keeps the source tab on target failure and sends the exact handoff ID when cancelling a retry', async () => {
  let cancelRetry!: (reason: unknown) => void;
  const retry = new Promise<string>((_, reject) => {
    cancelRetry = reject;
  });
  const targetFailure = new Error('Fixture target could not open');
  invoke.mockRejectedValueOnce(targetFailure).mockReturnValueOnce(retry).mockResolvedValueOnce(true);
  const report = mountSource();
  const move = page.getByRole('button', { name: 'Move to New Window' });
  await move.click();
  await expect.poll(() => report.mock.calls.length).toBe(1);
  expect(report).toHaveBeenCalledWith(targetFailure);
  await expect.element(move).toBeEnabled();
  await move.click();
  await expect.element(move).toBeDisabled();
  const args = invoke.mock.calls[1][1] as { target: { transfer: string } };
  await page.getByRole('button', { name: 'Cancel handoff' }).click();
  expect(invoke).toHaveBeenLastCalledWith('editor_window_cancel', { transfer: args.target.transfer });
  cancelRetry({ code: 'TRANSFER_CANCELLED', message: 'Fixture cancelled' });
  await expect.element(move).toBeEnabled();
  await expect.element(page.getByRole('tab', { name: 'handoff.md' })).toBeVisible();
  expect(report).toHaveBeenCalledOnce();
});

it('acknowledges a received handoff and renders the unsaved document in its selected Markdown view', async () => {
  invoke.mockResolvedValueOnce(context).mockResolvedValueOnce(undefined);
  const report = vi.fn();
  render(
    <ContentWindow
      app={{
        dark: false,
        prompts: [],
        answer: vi.fn(),
        report,
        error: '',
        setError: vi.fn(),
        closeHandler: { current: vi.fn() },
      }}
      target={{ kind: 'file', context: 'source-context', transfer: 'fixture-handoff', document }}
    />,
  );
  await expect.element(page.getByRole('heading', { name: 'Unsaved handoff fixture' })).toBeVisible();
  await expect
    .element(page.getByRole('button', { name: 'Preview', exact: true }))
    .toHaveAttribute('aria-pressed', 'true');
  expect(invoke.mock.calls.map(([command]) => command)).toEqual(['file_context_open', 'editor_window_ready']);
  expect(invoke).toHaveBeenLastCalledWith('editor_window_ready', { error: null });
  expect(report).not.toHaveBeenCalled();
});
