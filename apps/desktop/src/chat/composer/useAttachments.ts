import { useEffect, useRef, useState, type RefObject } from 'react';
import { call, failure, listen } from '../../bridge/client';
import type { AttachmentInput } from '../../bridge/files';
import { fileDropElement } from '../../transfers/useFileDrop';

const imageType = /^image\/(?:png|jpeg|webp|gif)$/;
const MAX_BYTES = 4 * 1024 * 1024;
export const hasImage = (files: File[]) => files.some((file) => file.type.startsWith('image/'));
export const hasImageItem = (data: DataTransfer) =>
  Array.from(data.items).some((item) => item.kind === 'file' && item.type.startsWith('image/'));

export function useAttachments(context: string | undefined, area: RefObject<HTMLElement | null>) {
  const [files, setFiles] = useState<string[]>([]);
  const [pending, setPending] = useState(0);
  const [error, setError] = useState('');
  const current = useRef(context);
  current.current = context;
  useEffect(() => {
    setFiles([]);
    setError('');
  }, [context]);

  const upload = async (items: readonly (File | AttachmentInput)[]) => {
    if (!context) return;
    setPending((value) => value + 1);
    setError('');
    try {
      for (const item of items) {
        if (!(item instanceof File)) continue;
        if (!imageType.test(item.type)) throw new Error('Choose a PNG, JPEG, WebP, or GIF image.');
        if (item.size > MAX_BYTES) throw new Error('Images must be 4 MiB or smaller.');
      }
      for (const item of items) {
        if (current.current !== context) break;
        let input: AttachmentInput;
        if (item instanceof File) {
          input = { kind: 'image', name: item.name, bytes: Array.from(new Uint8Array(await item.arrayBuffer())) };
        } else input = item;
        if (current.current !== context) break;
        const paths = await call('file_upload_attachment', { context, input });
        if (current.current === context) setFiles((existing) => [...existing, ...paths]);
      }
    } catch (error) {
      if (current.current === context) setError(failure(error).message);
    } finally {
      setPending((value) => value - 1);
    }
  };
  const uploadRef = useRef(upload);
  uploadRef.current = upload;
  useEffect(
    () =>
      listen((event) => {
        if (
          event.kind === 'files_dropped' &&
          current.current &&
          area.current?.contains(fileDropElement(event.x, event.y))
        ) {
          void uploadRef.current([{ kind: 'drop', token: event.token }]);
        }
      }),
    [area],
  );

  return {
    files,
    pending: pending > 0,
    error,
    upload,
    remove: (paths: string[]) => setFiles((files) => files.filter((path) => !paths.includes(path))),
  };
}
