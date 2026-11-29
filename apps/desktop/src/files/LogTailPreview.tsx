import { ErrorText } from '../i18n/controls';
import { useI18n } from '../i18n';
import { useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { failure } from '../bridge/client';
import { readTail } from './preview';
import type { TailBuffer } from './tabs';

export default function LogTailPreview({ file, actions }: { file: TailBuffer; actions: ReactNode }) {
  const { t } = useI18n();
  const [chunk, setChunk] = useState(file.tail);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [query, setQuery] = useState('');
  const viewport = useRef<HTMLPreElement>(null);
  const search = query.toLowerCase();
  const text = search
    ? chunk.text
        .split('\n')
        .filter((line) => line.toLowerCase().includes(search))
        .join('\n')
    : chunk.text;
  useLayoutEffect(() => {
    const element = viewport.current;
    if (element) element.scrollTop = !search && chunk.end_offset === chunk.total_bytes ? element.scrollHeight : 0;
  }, [chunk, search]);
  const load = async (earlier: boolean) => {
    setBusy(true);
    setError('');
    try {
      const next = await readTail(file.context, file.path, earlier ? chunk.start_offset : null);
      if (earlier && (next.revision !== chunk.revision || next.end_offset !== chunk.start_offset)) {
        setError('The file changed while paging. Refresh the tail to continue.');
      } else setChunk(next);
    } catch (error) {
      setError(failure(error).message);
    } finally {
      setBusy(false);
    }
  };
  const disabled = busy || !file.context || !!file.transferring || !!file.pendingMove;
  return (
    <section className="file-preview" aria-label={t('Read-only log tail')}>
      <div className="preview-toolbar">
        <button disabled={disabled || !chunk.truncated_head} onClick={() => void load(true)}>
          {t('Load earlier')}
        </button>
        <button disabled={disabled} onClick={() => void load(false)}>
          {t('Refresh tail')}
        </button>
        <input
          type="search"
          aria-label={t('Filter lines in this chunk')}
          placeholder={t('Filter lines')}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
        <span className="preview-range" role="status">
          {t('Bytes {start}–{end} of {total}', {
            start: chunk.start_offset.toLocaleString(),
            end: chunk.end_offset.toLocaleString(),
            total: chunk.total_bytes.toLocaleString(),
          })}
        </span>
        <span className="spacer" />
        {actions}
      </div>
      <ErrorText message={error} />
      <pre className="log-tail-text" tabIndex={0} ref={viewport}>
        {text || (search ? t('No matching lines.') : '')}
      </pre>
    </section>
  );
}
