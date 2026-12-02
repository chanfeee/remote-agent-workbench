import { useI18n } from '../i18n';
import { Columns2, Rows3 } from 'lucide-react';
import { memo, useCallback, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from 'react';
import { mapPatchRows, parseChanges, patchRows, type PatchHunk } from './patch';
import './changes.css';

const WINDOW_THRESHOLD = 300;
const ROW_HEIGHT = 20;
const HEADER_HEIGHT = 28;
const SCROLL_STEP = 8 * ROW_HEIGHT;
const OVERSCAN = 2 * SCROLL_STEP;
const windowStyle = {
  '--change-row-height': `${ROW_HEIGHT}px`,
  '--change-header-height': `${HEADER_HEIGHT}px`,
} as CSSProperties;

function measureHunks(hunks: PatchHunk[], split: boolean) {
  let offset = 0;
  return hunks.map((hunk, index) => {
    const rows = split ? hunk.splitRowCount : hunk.unified.length;
    const top = offset;
    const rowTop = top + HEADER_HEIGHT;
    const rowBottom = rowTop + rows * ROW_HEIGHT;
    offset = rowBottom + (hunk.noNewline ? HEADER_HEIGHT : 0);
    return { hunk, index, rows, top, rowTop, rowBottom, bottom: offset };
  });
}

function hunkAt(hunks: ReturnType<typeof measureHunks>, top: number) {
  let first = 0;
  let end = hunks.length;
  while (first < end) {
    const middle = Math.floor((first + end) / 2);
    if (hunks[middle].bottom <= top) first = middle + 1;
    else end = middle;
  }
  return first;
}

function restoreWindowAnchor(hunks: PatchHunk[], split: boolean, top: number, layout: ReturnType<typeof measureHunks>) {
  const current = layout[hunkAt(layout, top)];
  if (!current) return top;
  const next = measureHunks(hunks, !split)[current.index];
  if (top < current.rowTop) return next.top + top - current.top;
  if (top >= current.rowBottom) return next.rowBottom + top - current.rowBottom;
  const rowIndex = Math.floor((top - current.rowTop) / ROW_HEIGHT);
  const row = patchRows(current.hunk, split, rowIndex, rowIndex + 1).next().value;
  if (!row) return next.rowTop;
  let index = 0;
  for (const candidate of patchRows(current.hunk, !split)) {
    if (row.after ? candidate.after === row.after : candidate.before === row.before)
      return next.rowTop + index * ROW_HEIGHT + ((top - current.rowTop) % ROW_HEIGHT);
    index++;
  }
  return next.rowTop;
}

export const ChangeView = memo(function ChangeView({
  diff,
  source,
}: {
  diff: string;
  source: 'agent' | 'command' | 'git';
}) {
  const { t } = useI18n();
  const [split, setSplit] = useState(false);
  const scroll = useRef<HTMLDivElement>(null);
  const anchor = useRef<{ selector: string; offset: number } | number | null>(null);
  const [viewport, setViewport] = useState({ top: 0, height: 0 });
  const parsed = useMemo(() => {
    try {
      return parseChanges(diff);
    } catch {
      return [];
    }
  }, [diff]);
  const windowed = useMemo(
    () =>
      parsed.reduce((count, hunk) => count + hunk.unified.length + 1 + Number(hunk.noNewline), 0) > WINDOW_THRESHOLD,
    [parsed],
  );
  const layout = useMemo(() => (windowed ? measureHunks(parsed, split) : []), [parsed, split, windowed]);
  const syncViewport = useCallback(() => {
    const area = scroll.current;
    if (!area) return;
    const top = Math.floor(area.scrollTop / SCROLL_STEP) * SCROLL_STEP;
    const height = area.clientHeight;
    setViewport((previous) => (previous.top === top && previous.height === height ? previous : { top, height }));
  }, []);
  const changeLayout = (value: boolean) => {
    if (value === split) return;
    const area = scroll.current;
    if (area && windowed) anchor.current = restoreWindowAnchor(parsed, split, area.scrollTop, layout);
    else if (area) {
      const nodes = area.querySelectorAll<HTMLElement>('.change-row');
      const top = area.scrollTop;
      // In both layouts, rows flow vertically and their offsets use the same scroll area.
      let first = 0;
      let end = nodes.length;
      while (first < end) {
        const middle = Math.floor((first + end) / 2);
        if (nodes[middle].offsetTop <= top) first = middle + 1;
        else end = middle;
      }
      const node = nodes[Math.max(0, first - 1)];
      const hunk = node?.parentElement?.dataset.hunk;
      if (node && hunk !== undefined) {
        const line = node.dataset.after
          ? `[data-after="${node.dataset.after}"]`
          : `[data-before="${node.dataset.before}"]`;
        anchor.current = {
          selector: `[data-hunk="${hunk}"] ${line}`,
          offset: top - node.offsetTop,
        };
      }
    }
    setSplit(value);
  };
  useLayoutEffect(() => {
    const area = scroll.current;
    const saved = anchor.current;
    if (!area) return;
    if (typeof saved === 'number') area.scrollTop = saved;
    else if (saved) {
      const node = area.querySelector<HTMLElement>(saved.selector);
      if (node) area.scrollTop = node.offsetTop + saved.offset;
    }
    anchor.current = null;
    if (windowed) syncViewport();
  }, [layout, split, syncViewport, windowed]);
  useLayoutEffect(() => {
    const area = scroll.current;
    if (!area || !windowed) return;
    const observer = new ResizeObserver(syncViewport);
    observer.observe(area);
    return () => observer.disconnect();
  }, [syncViewport, windowed]);

  const renderHunk = (hunk: PatchHunk, index: number, visible?: (typeof layout)[number]) => {
    const first = visible
      ? Math.min(visible.rows, Math.max(0, Math.floor((windowTop - visible.rowTop) / ROW_HEIGHT)))
      : undefined;
    const last = visible
      ? Math.max(0, Math.min(visible.rows, Math.ceil((windowBottom - visible.rowTop) / ROW_HEIGHT)))
      : undefined;
    return (
      <section key={index} data-hunk={index} style={visible && { top: visible.top }}>
        <div className="change-hunk">
          {hunk.label}
          {hunk.omitted && <span>{t('Unchanged lines omitted')}</span>}
        </div>
        {visible && !!first && <div aria-hidden="true" style={{ height: first * ROW_HEIGHT }} />}
        {mapPatchRows(
          hunk,
          split,
          (before, after, changed, i) => (
            <div key={i} className="change-row" data-before={before?.number} data-after={after?.number}>
              <span className="change-number">{before?.number}</span>
              {split ? (
                <>
                  <code className={changed ? (before ? 'deletion' : 'change-blank') : ''}>{before?.text || ' '}</code>
                  <span className="change-number">{after?.number}</span>
                  <code className={changed ? (after ? 'addition' : 'change-blank') : ''}>{after?.text || ' '}</code>
                </>
              ) : (
                <>
                  <span className="change-number">{after?.number}</span>
                  <code className={changed ? (before ? 'deletion' : 'addition') : ''}>
                    <span className="change-sign">{changed ? (before ? '−' : '+') : ' '}</span>
                    {(after ?? before)?.text || ' '}
                  </code>
                </>
              )}
            </div>
          ),
          first,
          last,
        )}
        {hunk.noNewline && (
          <div
            className="change-hunk"
            style={visible && last !== undefined ? { marginTop: (visible.rows - last) * ROW_HEIGHT } : undefined}
          >
            {t('No newline at end of file')}
          </div>
        )}
      </section>
    );
  };
  const windowTop = viewport.top - OVERSCAN;
  const windowBottom = viewport.top + viewport.height + OVERSCAN;
  const visibleHunks = windowed ? layout.slice(hunkAt(layout, windowTop), hunkAt(layout, windowBottom) + 1) : [];

  return (
    <section className="change-view" aria-label={t('File changes')}>
      <div className="change-toolbar">
        <div className="change-summary">
          <span className={`change-source change-source-${source}`}>
            {t(
              source === 'agent'
                ? 'Agent changes'
                : source === 'git'
                  ? 'Git Changes'
                  : 'Workspace changes during command',
            )}
          </span>
          <span>
            {parsed.length
              ? t('Changed sections')
              : diff.trim()
                ? t('Original patch · Split view unavailable')
                : t('No changes recorded')}
          </span>
        </div>
        {!!parsed.length && (
          <div className="change-layout" role="group" aria-label={t('Diff layout')}>
            <button aria-pressed={!split} onClick={() => changeLayout(false)}>
              <Rows3 size={13} />
              {t('Unified')}
            </button>
            <button aria-pressed={split} onClick={() => changeLayout(true)}>
              <Columns2 size={13} />
              {t('Split')}
            </button>
          </div>
        )}
      </div>
      {split && !!parsed.length && (
        <div className="change-sides">
          <span>{t('Before')}</span>
          <span>{t('After')}</span>
        </div>
      )}
      <div
        className="change-scroll"
        ref={scroll}
        data-layout={split ? 'split' : 'unified'}
        onScroll={windowed ? syncViewport : undefined}
      >
        {windowed ? (
          <div className="change-window" style={{ ...windowStyle, height: layout.at(-1)?.bottom }}>
            {visibleHunks.map((visible) => renderHunk(visible.hunk, visible.index, visible))}
          </div>
        ) : parsed.length ? (
          parsed.map((hunk, index) => renderHunk(hunk, index))
        ) : (
          <pre className="change-raw">{diff}</pre>
        )}
      </div>
    </section>
  );
});
