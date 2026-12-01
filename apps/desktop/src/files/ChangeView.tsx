import { useI18n } from '../i18n';
import { Columns2, Rows3 } from 'lucide-react';
import { memo, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { parseChanges } from './patch';
import './changes.css';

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
  const anchor = useRef<{ selector: string; offset: number } | null>(null);
  const parsed = useMemo(() => {
    try {
      return parseChanges(diff);
    } catch {
      return [];
    }
  }, [diff]);
  const changeLayout = (value: boolean) => {
    if (value === split) return;
    const area = scroll.current;
    if (area) {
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
    const node = saved ? area?.querySelector<HTMLElement>(saved.selector) : null;
    if (area && node && saved) area.scrollTop = node.offsetTop + saved.offset;
    anchor.current = null;
  }, [split]);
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
      <div className="change-scroll" ref={scroll} data-layout={split ? 'split' : 'unified'}>
        {parsed.length ? (
          parsed.map((hunk, index) => (
            <section key={index} data-hunk={index}>
              <div className="change-hunk">
                {hunk.label}
                {hunk.omitted && <span>{t('Unchanged lines omitted')}</span>}
              </div>
              {(split ? hunk.split : hunk.unified).map((row, i) => (
                <div key={i} className="change-row" data-before={row.before?.number} data-after={row.after?.number}>
                  <span className="change-number">{row.before?.number}</span>
                  {split ? (
                    <>
                      <code className={row.changed ? (row.before ? 'deletion' : 'change-blank') : ''}>
                        {row.before?.text || ' '}
                      </code>
                      <span className="change-number">{row.after?.number}</span>
                      <code className={row.changed ? (row.after ? 'addition' : 'change-blank') : ''}>
                        {row.after?.text || ' '}
                      </code>
                    </>
                  ) : (
                    <>
                      <span className="change-number">{row.after?.number}</span>
                      <code className={row.changed ? (row.before ? 'deletion' : 'addition') : ''}>
                        <span className="change-sign">{row.changed ? (row.before ? '−' : '+') : ' '}</span>
                        {(row.after ?? row.before)?.text || ' '}
                      </code>
                    </>
                  )}
                </div>
              ))}
              {hunk.noNewline && <div className="change-hunk">{t('No newline at end of file')}</div>}
            </section>
          ))
        ) : (
          <pre className="change-raw">{diff}</pre>
        )}
      </div>
    </section>
  );
});
