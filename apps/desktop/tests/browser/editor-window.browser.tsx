import { Tooltip } from 'radix-ui';
import { useState, useSyncExternalStore } from 'react';
import { beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { ContentWindow } from '../../src/app/ContentWindow';
import { call } from '../../src/bridge/client';
import type { FileDocument } from '../../src/bridge/editor';
import type { FileContext } from '../../src/bridge/files';
import type { AppEvent } from '../../src/bridge/types';
import { EditorHeader } from '../../src/files/EditorHeader';
import { FileTabs } from '../../src/files/tabs';
import { useFileWindows } from '../../src/files/useFileWindows';
import { render } from './render';
import '../../src/styles/controls.css';
import '../../src/styles/editor.css';

const listeners = vi.hoisted(() => new Set<(event: AppEvent) => unknown>());
vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: vi.fn(),
  listen: (fn: (event: AppEvent) => unknown) => {
    listeners.add(fn);
    return () => {
      listeners.delete(fn);
    };
  },
}));

const invoke = vi.mocked(call);
const context: FileContext = { id: 'file-context', server: 'fixture', path: '/project', kind: 'server' };
const document = {
  kind: 'text',
  server: context.server,
  root: context.path,
  path: 'handoff.md',
  mode: 'preview',
  text: '# Unsaved handoff fixture\n\n[External report](/reports/results.csv)',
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
  const editor = page.getByRole('region', { name: 'File editor' });
  const handoffPath = editor.getByText('/project/handoff.md', { exact: true });
  await expect.element(handoffPath).toBeVisible();
  await expect
    .element(page.getByRole('button', { name: 'Preview', exact: true }))
    .toHaveAttribute('aria-pressed', 'true');
  expect(invoke.mock.calls.map(([command]) => command)).toEqual(['file_context_open', 'editor_window_ready']);
  expect(invoke).toHaveBeenLastCalledWith('editor_window_ready', { error: null });

  const reports = { ...context, id: 'report-context', path: '/reports' };
  invoke
    .mockResolvedValueOnce(reports)
    .mockResolvedValueOnce({ path: 'results.csv', text: 'Run,Result\nOne,Passed', revision: 'report' });
  await page.getByRole('link', { name: 'External report' }).click();
  await expect.element(page.getByRole('tab', { name: 'results.csv' })).toHaveAttribute('aria-selected', 'true');
  await expect.element(editor.getByText('/reports/results.csv', { exact: true })).toBeVisible();
  await expect.element(page.getByRole('cell', { name: 'Passed' })).toBeVisible();
  expect(invoke).toHaveBeenCalledWith('file_context_open', {
    operationId: expect.any(String),
    server: context.server,
    path: reports.path,
  });
  invoke.mockResolvedValueOnce(undefined);
  await page.getByRole('button', { name: 'Close results.csv' }).click();
  await expect.poll(() => invoke.mock.calls.at(-1)).toEqual(['file_context_close', { id: reports.id }]);
  await expect.element(handoffPath).toBeVisible();

  const renamed = { ...context, id: 'renamed-context', server: 'renamed-fixture' };
  invoke.mockResolvedValueOnce(renamed).mockResolvedValueOnce('saved-revision').mockResolvedValue(undefined);
  for (const listener of listeners)
    listener({
      kind: 'server_invalidated',
      server_id: 'fixture-server',
      server: context.server,
      next_name: renamed.server,
      endpoint_changed: false,
    });
  await expect.element(page.getByText(renamed.server, { exact: true })).toBeVisible();
  await expect.element(page.getByRole('heading', { name: 'Unsaved handoff fixture' })).toBeVisible();
  await page.getByRole('button', { name: /^Save file/ }).click();
  await expect
    .poll(() => invoke.mock.calls.at(-1))
    .toEqual([
      'file_write',
      { context: renamed.id, path: document.path, text: document.text, revision: document.revision },
    ]);
  expect(invoke).toHaveBeenCalledWith('file_context_open', {
    operationId: expect.any(String),
    server: renamed.server,
    path: document.root,
  });
  expect(report).not.toHaveBeenCalled();
});
