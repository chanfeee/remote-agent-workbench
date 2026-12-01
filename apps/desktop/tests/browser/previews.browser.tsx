import { Tooltip } from 'radix-ui';
import { useState } from 'react';
import { beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { call, openLink } from '../../src/bridge/client';
import type { PreviewView } from '../../src/bridge/editor';
import { ChangeView } from '../../src/files/ChangeView';
import FileSurface from '../../src/files/FileSurface';
import ImagePreview from '../../src/files/ImagePreview';
import { MarkdownPreview } from '../../src/files/MarkdownPreview';
import PdfPreview from '../../src/files/PdfPreview';
import type { Buffer, PreviewBuffer, ReadyFile } from '../../src/files/tabs';
import { ResizeHandle } from '../../src/ui/ResizeHandle';
import { previewMarkdown, previewPdf, previewSvg } from '../preview-data';
import { PreviewFixture } from '../preview.fixture';
import { render } from './render';
import '../../src/styles/controls.css';

vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: vi.fn(),
  openLink: vi.fn(),
}));
const invoke = vi.mocked(call);
beforeEach(() => {
  invoke.mockReset();
  vi.mocked(openLink).mockReset().mockResolvedValue(undefined);
});

const identity = { key: 'fixture', context: 'fixture-files', server: 'fixture', root: '/project' };
const image: PreviewBuffer = {
  ...identity,
  path: 'diagram.svg',
  preview: { format: 'image', mime: 'image/svg+xml', data: previewSvg.buffer },
};
const note: Buffer = {
  ...identity,
  path: 'notes/readme.md',
  text: previewMarkdown,
  original: '',
  revision: 'fixture',
  saving: false,
};

const imagePath = '预览.PNG';

async function openPreviewImage() {
  render(
    <Tooltip.Provider>
      <div style={{ display: 'flex', width: 760, height: 440 }}>
        <PreviewFixture app={{ dark: false, report: vi.fn() }} paths={[imagePath]} />
      </div>
    </Tooltip.Provider>,
  );
  await page.getByRole('button', { name: `Open ${imagePath}` }).click();
}

it.each(['custom protocol', 'postMessage'] as const)(
  'opens a PNG over %s without starting a download',
  async (transport) => {
    const canvas = document.createElement('canvas');
    canvas.width = 3;
    canvas.height = 2;
    const bytes = Uint8Array.from(atob(canvas.toDataURL('image/png').split(',')[1]), (byte) => byte.charCodeAt(0));
    invoke.mockResolvedValueOnce(transport === 'custom protocol' ? bytes.buffer : [...bytes]);

    await openPreviewImage();
    await expect.element(page.getByRole('img', { name: imagePath, exact: true })).toBeVisible();
    await expect.element(page.getByText('3 × 2', { exact: true })).toBeVisible();
    expect(invoke).toHaveBeenCalledExactlyOnceWith('file_preview_read', {
      context: 'preview-fixture',
      path: imagePath,
      operationId: expect.any(String),
    });
  },
);

it('shows the download option after the preview exceeds its byte limit', async () => {
  const message = 'Preview supports files up to 50 MiB. Download this file to open it locally.';
  invoke.mockRejectedValueOnce({ code: 'PREVIEW_TOO_LARGE', message });
  await openPreviewImage();
  await expect.element(page.getByRole('alert').getByText(message, { exact: true })).toBeVisible();
  await expect.element(page.getByRole('button', { name: 'Download', exact: true })).toBeVisible();
  expect(invoke).toHaveBeenCalledTimes(1);
});

it('loads a local image fixture and preserves fit, zoom and actual-size choices', async () => {
  function Fixture() {
    const [view, setView] = useState<PreviewView>({ scale: 'fit' });
    return <ImagePreview file={{ ...image, previewView: view }} onView={setView} actions={null} />;
  }
  render(<Fixture />);
  const fit = page.getByRole('button', { name: 'Fit', exact: true });
  const actual = page.getByRole('button', { name: '100%', exact: true });
  await expect.element(page.getByRole('img', { name: 'diagram.svg' })).toBeVisible();
  await expect.element(page.getByText('360 × 220', { exact: true })).toBeVisible();
  await expect.element(fit).toHaveAttribute('aria-pressed', 'true');
  await actual.click();
  await expect.element(actual).toHaveAttribute('aria-pressed', 'true');
  await page.getByRole('button', { name: 'Zoom in' }).click();
  await expect.element(page.getByText('125%', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Zoom out' }).click();
  await expect.element(actual).toHaveAttribute('aria-pressed', 'true');
  await fit.click();
  await expect.element(fit).toHaveAttribute('aria-pressed', 'true');
});

it('resolves clicked Markdown links across roots while keeping image reads within the workspace', async () => {
  invoke.mockResolvedValue(previewSvg.buffer);
  const report = vi.fn();
  const openFile = vi.fn().mockResolvedValue(undefined);
  const file = { ...note, text: `${note.text}\n![Outside diagram](../../diagram.svg)` };
  render(<MarkdownPreview file={file} onOpenFile={openFile} report={report} />);
  await expect.element(page.getByRole('img', { name: 'Diagram' })).toBeVisible();
  expect(invoke).toHaveBeenCalledWith('file_preview_read', {
    context: identity.context,
    path: 'notes/diagram.svg',
    operationId: expect.any(String),
  });
  await expect
    .element(page.getByText('Outside diagram', { exact: true }))
    .toHaveAttribute('title', expect.stringContaining('outside'));
  expect(invoke).toHaveBeenCalledTimes(1);
  await page.getByRole('link', { name: 'Next' }).click();
  expect(openFile).toHaveBeenCalledExactlyOnceWith({ root: note.root, path: 'notes/next.md', external: false });
  await page.getByRole('link', { name: 'Outside' }).click();
  expect(openFile).toHaveBeenLastCalledWith({ root: '/', path: 'private.md', external: true });
  expect(report).not.toHaveBeenCalled();
});

it('shows a PDF page, navigation bounds, zoom and fit-width controls using synthetic bytes', async () => {
  const file: PreviewBuffer = {
    ...identity,
    path: 'fixture.pdf',
    preview: { format: 'pdf', mime: 'application/pdf', data: previewPdf().buffer },
  };
  const onView = vi.fn();
  render(
    <div style={{ height: 620, width: 740, display: 'flex', flexDirection: 'column' }}>
      <PdfPreview file={file} actions={null} onView={onView} />
    </div>,
  );
  const current = page.getByRole('spinbutton', { name: 'Page number' });
  const next = page.getByRole('button', { name: 'Next page' });
  const previous = page.getByRole('button', { name: 'Previous page' });
  await expect.element(next).toBeEnabled();
  await expect.element(previous).toBeDisabled();
  await expect.element(current).toHaveValue(1);
  await next.click();
  await expect.element(current).toHaveValue(2);
  await expect.element(next).toBeDisabled();
  await previous.click();
  await expect.element(current).toHaveValue(1);
  await page.getByRole('button', { name: 'Zoom in' }).click();
  await expect.poll(() => onView.mock.lastCall?.[0]?.scale).toEqual(expect.any(Number));
  await page.getByRole('button', { name: 'Fit width' }).click();
  await expect.poll(() => onView.mock.lastCall?.[0]?.scale).toBe('fit');
});

it('offers reload and download for an undecodable image and reports a failed download', async () => {
  const reload = vi.fn();
  const file: ReadyFile = {
    ...image,
    status: 'ready',
    preview: { ...image.preview, data: new Uint8Array([1, 2, 3]).buffer },
  };
  invoke.mockRejectedValueOnce(new Error('Fixture download unavailable'));
  render(
    <Tooltip.Provider>
      <FileSurface
        active={file}
        dark={false}
        onSave={vi.fn()}
        onRetry={reload}
        onChange={vi.fn()}
        onDismissConflict={vi.fn()}
        onDiscardConflict={vi.fn()}
        onMode={vi.fn()}
        onPreviewView={vi.fn()}
        onOpenFile={vi.fn().mockResolvedValue(undefined)}
      />
    </Tooltip.Provider>,
  );
  await expect
    .element(page.getByRole('alert'))
    .toHaveTextContent('This image could not be decoded. Download it to open it locally.');
  await page.getByRole('button', { name: 'Reload preview' }).click();
  expect(reload).toHaveBeenCalledExactlyOnceWith(identity.key);
  await page.getByRole('button', { name: 'Download file' }).click();
  await expect.element(page.getByText('Fixture download unavailable', { exact: true })).toBeVisible();
  expect(invoke).toHaveBeenCalledExactlyOnceWith('transfer_download', {
    context: identity.context,
    source: image.path,
  });
});

it('switches a valid diff between split and unified and falls back for an invalid patch', async () => {
  function Fixture() {
    const [diff, setDiff] = useState('@@ -1 +1 @@\n-before\n+after\n');
    return (
      <>
        <button onClick={() => setDiff('fixture invalid patch')}>Show invalid patch</button>
        <ChangeView diff={diff} source="agent" />
      </>
    );
  }
  render(<Fixture />);
  const split = page.getByRole('button', { name: 'Split', exact: true });
  const unified = page.getByRole('button', { name: 'Unified', exact: true });
  await expect.element(unified).toHaveAttribute('aria-pressed', 'true');
  await split.click();
  await expect.element(split).toHaveAttribute('aria-pressed', 'true');
  await expect.element(page.getByText('Before', { exact: true })).toBeVisible();
  await unified.click();
  await expect.element(page.getByText('Before', { exact: true })).not.toBeInTheDocument();
  await page.getByRole('button', { name: 'Show invalid patch' }).click();
  await expect.element(page.getByText('Original patch · Split view unavailable', { exact: true })).toBeVisible();
  await expect.element(split).not.toBeInTheDocument();
});

it('moves a reversed resize separator by keyboard and clamps its range', async () => {
  function Fixture() {
    const [width, setWidth] = useState(286);
    return (
      <div style={{ display: 'flex', height: 100 }}>
        <ResizeHandle axis="x" label="Resize editor" value={width} min={280} max={300} reverse onChange={setWidth} />
      </div>
    );
  }
  render(<Fixture />);
  const handle = page.getByRole('separator', { name: 'Resize editor' });
  await handle.click();
  await userEvent.keyboard('{ArrowRight}');
  await expect.element(handle).toHaveAttribute('aria-valuenow', '280');
  await userEvent.keyboard('{ArrowLeft}');
  await expect.element(handle).toHaveAttribute('aria-valuenow', '288');
});
