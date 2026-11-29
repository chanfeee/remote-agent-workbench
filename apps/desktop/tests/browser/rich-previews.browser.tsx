import { Tooltip } from 'radix-ui';
import { beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import type { FileTailChunk } from '../../src/bridge/files';
import FileSurface from '../../src/files/FileSurface';
import type { Buffer } from '../../src/files/tabs';
import { useFiles } from '../../src/files/useFiles';
import { workspace } from './app-fixture';
import { render } from './render';
import '../../src/styles/editor.css';

vi.mock(import('../../src/bridge/client'), async (original) => ({ ...(await original()), call: vi.fn() }));
vi.mock(import('../../src/files/EditorSurface'), () => ({
  default: ({ active }: { active: Buffer }) => <textarea aria-label="Source editor" readOnly value={active.text} />,
}));
const invoke = vi.mocked(call);
const context = 'preview-fixture';

beforeEach(() => {
  invoke.mockReset().mockImplementation(async (command) => {
    if (command === 'file_context_close') return undefined;
    throw new Error(`Unexpected fixture command: ${command}`);
  });
});

function mountFile(path: string) {
  function Fixture() {
    const files = useFiles();
    const active = files.tabs.find((tab) => tab.key === files.selected[context]);
    const open = (path: string) => files.open(context, path, workspace.server, workspace.path);
    return (
      <Tooltip.Provider>
        <button onClick={() => void open(path)}>Open fixture</button>
        <div style={{ width: 760, height: 440, display: 'flex' }}>
          {active?.status === 'ready' && (
            <FileSurface
              active={active}
              dark={false}
              onSave={files.save}
              onRetry={files.retry}
              onChange={(key, text) => files.update(key, { text })}
              onDismissConflict={(key) => files.update(key, { conflict: undefined })}
              onDiscardConflict={files.discard}
              onMode={(key, mode, view) => files.update(key, { mode, view })}
              onPreviewView={files.setPreviewView}
              onOpenFile={(target) => files.openTarget({ ...workspace, id: context }, active.context, target)}
            />
          )}
        </div>
      </Tooltip.Provider>
    );
  }
  render(<Fixture />);
  return page.getByRole('button', { name: 'Open fixture' }).click();
}

async function switchToEditAndBack(previewName: string, source: string) {
  const view = page.getByRole('group', { name: 'File view' });
  const preview = page.getByRole('region', { name: previewName });
  const edit = view.getByRole('button', { name: 'Edit' });
  const show = view.getByRole('button', { name: 'Preview' });
  await expect.element(show).toHaveAttribute('aria-pressed', 'true');
  await edit.click();
  await expect.element(edit).toHaveAttribute('aria-pressed', 'true');
  await expect.element(page.getByRole('textbox', { name: 'Source editor' })).toHaveValue(source);
  await expect.element(preview).not.toBeInTheDocument();
  await show.click();
  await expect.element(show).toHaveAttribute('aria-pressed', 'true');
  await expect.element(preview).toBeVisible();
}

it('renders notebook cells and safe outputs and switches between preview and source', async () => {
  const png = document.createElement('canvas').toDataURL('image/png');
  const script = '<script>document.body.dataset.notebookScriptRan = "yes"</script>';
  const path = 'analysis.ipynb';
  const source = JSON.stringify({
    cells: [
      {
        cell_type: 'markdown',
        source: ['## Analysis summary\n\n', 'A **markdown** cell.\n\n', '[Report](../report.md)\n\n', script],
      },
      {
        cell_type: 'code',
        execution_count: 3,
        source: ['print("fixture")\n'],
        outputs: [
          { output_type: 'stream', name: 'stdout', text: ['Fixture stdout\n'] },
          { output_type: 'error', ename: 'ValueError', evalue: 'invalid fixture' },
          { output_type: 'display_data', data: { 'image/png': png.split(',')[1] } },
          { output_type: 'display_data', data: { 'text/html': script + '<b>Unsafe rich output</b>' } },
        ],
      },
    ],
  });
  invoke.mockResolvedValueOnce({ path, revision: 'notebook', text: source });
  await mountFile(path);
  const notebook = page.getByRole('region', { name: 'Notebook preview' });
  await expect.element(notebook.getByRole('heading', { name: 'Analysis summary' })).toBeVisible();
  await expect.element(notebook.getByText('markdown', { exact: true })).toBeVisible();
  await expect.element(notebook.getByText('In [3]')).toBeVisible();
  await expect.element(notebook.getByText('print("fixture")')).toBeVisible();
  await expect.element(notebook.getByText('Fixture stdout')).toBeVisible();
  await expect.element(notebook.getByText('ValueError: invalid fixture')).toBeVisible();
  const image = notebook.getByRole('img', { name: 'Notebook cell output' });
  await expect.element(image).toHaveAttribute('src', png);
  await expect.poll(() => (image.element() as HTMLImageElement).naturalWidth).toBeGreaterThan(0);
  expect(notebook.element().querySelector('script')).toBeNull();
  expect(document.body.dataset.notebookScriptRan).toBeUndefined();
  await expect.element(notebook.getByText('Unsafe rich output')).not.toBeInTheDocument();
  await switchToEditAndBack('Notebook preview', source);
  await expect.element(notebook.getByRole('heading', { name: 'Analysis summary' })).toBeVisible();
  invoke.mockResolvedValueOnce({ id: 'reports', server: workspace.server, path: '/projects', kind: 'server' });
  invoke.mockResolvedValueOnce({ path: 'report.md', text: '# Linked report', revision: 'report' });
  await notebook.getByRole('link', { name: 'Report' }).click();
  await expect.element(page.getByRole('textbox', { name: 'Source editor' })).toHaveValue('# Linked report');
  expect(invoke).toHaveBeenCalledWith('file_context_open', {
    operationId: expect.any(String),
    server: workspace.server,
    path: '/projects',
  });
  expect(invoke).toHaveBeenCalledWith('file_read', { context: 'reports', path: 'report.md' });
});

it.each([
  ['csv', ',', 'corrected, calibrated'],
  ['tsv', '\t', 'corrected\tcalibrated'],
])(
  'renders quoted %s fields, reports the visible row range and switches modes',
  async (extension, delimiter, value) => {
    const path = `results.${extension}`;
    const rows = Array.from({ length: 101 }, (_, index) => [`Sample ${index + 1}`, `"${value}"`].join(delimiter));
    const source = [['Sample', 'Result'].join(delimiter), ...rows].join('\n');
    invoke.mockResolvedValueOnce({ path, text: source, revision: extension });
    await mountFile(path);
    const table = page.getByRole('region', { name: 'Delimited table preview' });
    const status = table.getByRole('status');
    await expect.element(table.getByRole('columnheader', { name: 'Sample' })).toBeVisible();
    await expect.element(table.getByRole('columnheader', { name: 'Result' })).toBeVisible();
    await expect.element(table.getByRole('row', { name: /^Sample 1 corrected/ })).toBeVisible();
    expect(
      table
        .getByRole('row', { name: /^Sample 1 corrected/ })
        .getByRole('cell')
        .nth(1)
        .element().textContent,
    ).toBe(value);
    await expect.element(status).toHaveTextContent('1–100 of 101');
    await expect.element(table.getByRole('cell', { name: 'Sample 101', exact: true })).not.toBeInTheDocument();
    await table.getByRole('button', { name: 'Next' }).click();
    await expect.element(status).toHaveTextContent('101–101 of 101');
    await expect.element(table.getByRole('cell', { name: 'Sample 101', exact: true })).toBeVisible();
    await switchToEditAndBack('Delimited table preview', source);
    await expect.element(table.getByRole('cell', { name: 'Sample 1', exact: true })).toBeVisible();
  },
);

it('opens an oversized log at its tail, pages earlier, detects changed revisions and refreshes', async () => {
  const path = 'compute.log';
  const tail: FileTailChunk = {
    path,
    text: 'INFO Started\nWARN Threshold reached',
    start_offset: 200,
    end_offset: 300,
    total_bytes: 300,
    truncated_head: true,
    revision: 'first',
  };
  const earlier = { ...tail, text: 'INFO Earlier line', start_offset: 100, end_offset: 200 };
  const changed = { ...earlier, text: 'Inconsistent log data', start_offset: 0, end_offset: 100, revision: 'second' };
  const refreshed = { ...tail, text: 'WARN Fresh log line', end_offset: 350, total_bytes: 350, revision: 'second' };
  invoke
    .mockRejectedValueOnce({ code: 'FILE_TOO_LARGE', message: 'File exceeds the editor limit' })
    .mockResolvedValueOnce(tail)
    .mockResolvedValueOnce(earlier)
    .mockResolvedValueOnce(changed)
    .mockResolvedValueOnce(refreshed);
  await mountFile(path);
  const log = page.getByRole('region', { name: 'Read-only log tail' });
  const range = log.getByRole('status');
  await expect.element(range).toHaveTextContent('Bytes 200–300 of 300');
  await expect.element(log.getByText(/INFO Started/)).toBeVisible();

  const filter = log.getByRole('searchbox', { name: 'Filter lines in this chunk' });
  await filter.fill('warn');
  await expect.element(log.getByText('WARN Threshold reached', { exact: true })).toBeVisible();
  await expect.element(log.getByText(/INFO Started/)).not.toBeInTheDocument();
  await filter.fill('missing');
  await expect.element(log.getByText('No matching lines.')).toBeVisible();
  await filter.fill('');

  const loadEarlier = log.getByRole('button', { name: 'Load earlier' });
  await loadEarlier.click();
  await expect.element(range).toHaveTextContent('Bytes 100–200 of 300');
  await expect.element(log.getByText('INFO Earlier line')).toBeVisible();
  await loadEarlier.click();
  const alert = log.getByRole('alert');
  await expect.element(alert).toHaveTextContent('The file changed while paging. Refresh the tail to continue.');
  await expect.element(log.getByText('INFO Earlier line')).toBeVisible();
  await expect.element(log.getByText('Inconsistent log data')).not.toBeInTheDocument();

  await log.getByRole('button', { name: 'Refresh tail' }).click();
  await expect.element(range).toHaveTextContent('Bytes 200–350 of 350');
  await expect.element(log.getByText('WARN Fresh log line')).toBeVisible();
  await expect.element(alert).not.toBeInTheDocument();
  expect(invoke.mock.calls).toEqual([
    ['file_read', { context, path }],
    ...[null, 200, 100, null].map((endOffset) => [
      'file_read_tail',
      { context, path, maxBytes: 256 * 1024, endOffset },
    ]),
  ]);
});
