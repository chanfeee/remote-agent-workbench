import { call, failure, operationId } from '../bridge/client';
import type { FileTailChunk } from '../bridge/files';
import type { TextFile } from '../bridge/types';

export interface PreviewContent {
  preview: { format: 'pdf' | 'image'; mime: string; data: ArrayBuffer };
}
export interface TailContent {
  tail: FileTailChunk;
}
export type FileContent = TextFile | PreviewContent | TailContent;

const images: Record<string, string> = {
  png: 'image/png',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  webp: 'image/webp',
  gif: 'image/gif',
  bmp: 'image/bmp',
  svg: 'image/svg+xml',
};
export function previewType(path: string) {
  const extension = /\.([^./]+)$/.exec(path)?.[1].toLowerCase() ?? '';
  if (extension === 'pdf') return { format: 'pdf' as const, mime: 'application/pdf' };
  return Object.hasOwn(images, extension) ? { format: 'image' as const, mime: images[extension] } : null;
}
export const isMarkdown = (path: string) => /\.(md|markdown|mdown)$/i.test(path);

export async function readPreview(context: string, path: string, signal: AbortSignal) {
  signal.throwIfAborted();
  const id = operationId();
  const cancel = () => {
    void call('cancel_operation', { id }).catch(() => {});
  };
  signal.addEventListener('abort', cancel, { once: true });
  try {
    const data = await call('file_preview_read', { context, path, operationId: id });
    signal.throwIfAborted();
    // Tauri serializes raw IPC bytes as a JSON array on its postMessage fallback.
    return Array.isArray(data) ? Uint8Array.from(data).buffer : data;
  } finally {
    signal.removeEventListener('abort', cancel);
  }
}
export function scientificPreview(path: string) {
  if (/\.ipynb$/i.test(path)) return 'notebook';
  if (/\.[ct]sv$/i.test(path)) return 'table';
  return null;
}

export const readTail = (context: string, path: string, endOffset: number | null = null) =>
  call('file_read_tail', { context, path, maxBytes: 256 * 1024, endOffset });

export async function readFile(
  context: string,
  path: string,
  signal: AbortSignal,
  source = false,
): Promise<FileContent> {
  signal.throwIfAborted();
  const type = previewType(path);
  if (type && !source) return { preview: { ...type, data: await readPreview(context, path, signal) } };
  try {
    return await call('file_read', { context, path });
  } catch (error) {
    if (failure(error).code !== 'FILE_TOO_LARGE') throw error;
    signal.throwIfAborted();
    return { tail: await readTail(context, path) };
  }
}
