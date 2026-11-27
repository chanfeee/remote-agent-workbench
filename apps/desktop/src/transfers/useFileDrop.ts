import { useEffect, useRef, useState } from 'react';
import { call, listen, onFileDrag } from '../bridge/client';
import type { Granted } from '../bridge/files';
import { isMac } from '../bridge/platform';

export const composerDropTarget = '[data-composer-drop]';

export function fileDropElement(x: number, y: number) {
  // Wry's macOS drag callback supplies Cocoa points. Windows supplies physical pixels.
  const scale = isMac ? 1 : devicePixelRatio;
  return document.elementFromPoint(x / scale, y / scale);
}

function dropTarget(element: HTMLElement, x: number, y: number): string | null {
  const hit = fileDropElement(x, y);
  if (!hit || !element.contains(hit)) return null;
  const row = hit.closest<HTMLElement>('[data-upload-target]');
  return row?.dataset.uploadTarget ?? '';
}
export function useFileDrop(
  enabled: boolean,
  upload: (parent: string, grant: Granted) => Promise<void>,
  report: (error: unknown) => void,
) {
  const area = useRef<HTMLElement>(null);
  const [target, setTarget] = useState<string | null>(null);
  const current = useRef({ enabled, upload, report });
  current.current = { enabled, upload, report };
  useEffect(() => {
    let disposed = false;
    let stopNative: (() => void) | undefined;
    const locate = (x: number, y: number) => (area.current ? dropTarget(area.current, x, y) : null);
    void onFileDrag((position) => setTarget(position ? locate(position.x, position.y) : null))
      .then((stop) => {
        if (disposed) stop();
        else stopNative = stop;
      })
      .catch(report);
    const stop = listen((event) => {
      if (event.kind !== 'files_dropped') return;
      if (fileDropElement(event.x, event.y)?.closest(composerDropTarget)) {
        setTarget(null);
        return;
      }
      const destination = locate(event.x, event.y);
      setTarget(null);
      if (destination === null || !current.current.enabled) {
        void call('transfer_discard_grant', { token: event.token }).catch(current.current.report);
        if (destination !== null) current.current.report({ message: 'Files are not ready for uploads yet.' });
      } else
        void current.current
          .upload(destination, { token: event.token, names: event.names })
          .catch(current.current.report);
    });
    return () => {
      disposed = true;
      stopNative?.();
      stop();
    };
  }, [report]);
  return { area, target };
}
