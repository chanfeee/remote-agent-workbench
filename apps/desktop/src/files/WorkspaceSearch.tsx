import { ErrorText } from '../i18n/controls';
import { useI18n } from '../i18n';
import { useCallback, useEffect, useState } from 'react';
import { call } from '../bridge/client';
import type { EditorLocation } from '../bridge/editor';
import { Modal } from '../ui/controls';
import { loadEditorSurface } from './FileSurface';
import { useWorkspacePages } from './useWorkspacePages';

export function WorkspaceSearch({
  context,
  onOpen,
  onClose,
}: {
  context: string;
  onOpen: (path: string, location: EditorLocation) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [query, setQuery] = useState('');
  const [glob, setGlob] = useState('');
  const [caseSensitive, setCaseSensitive] = useState(false);
  useEffect(() => {
    // Load Monaco while the user searches so the first match can reveal immediately.
    void loadEditorSurface().catch((error) => console.error('Could not preload the file editor', error));
  }, []);
  const load = useCallback(
    async (cursor?: string) => {
      if (!query) return { items: [], next: null, truncated: false };
      const page = await call('file_search', { context, query, glob: glob || undefined, caseSensitive, cursor });
      return { items: page.matches, next: page.next_cursor, truncated: page.truncated };
    },
    [context, query, glob, caseSensitive],
  );
  const page = useWorkspacePages(load, 200);
  return (
    <Modal closeLabel={t('Close')} title={t('Workspace Search')} onClose={onClose} wide className="workspace-tool">
      <div className="workspace-search-fields">
        <label className="field">
          <span>{t('Search text')}</span>
          <input autoFocus value={query} onChange={(event) => setQuery(event.target.value)} />
        </label>
        <label className="field">
          <span>{t('File glob')}</span>
          <input placeholder="*.rs" value={glob} onChange={(event) => setGlob(event.target.value)} />
        </label>
        <label className="workspace-case">
          <input type="checkbox" checked={caseSensitive} onChange={(event) => setCaseSensitive(event.target.checked)} />
          {t('Match case')}
        </label>
      </div>
      <ErrorText message={page.error} />
      <ul className="workspace-results" aria-label={t('Text matches')} aria-busy={!!query && page.loading}>
        {page.items.map((match, index) => (
          <li key={index}>
            <button onClick={() => onOpen(match.path, { line: match.line, column: match.column })}>
              <strong>
                {match.path}:{match.line}:{match.column}
              </strong>
              <code>{match.text}</code>
            </button>
          </li>
        ))}
      </ul>
      {query && page.loading && <p role="status">{t('Searching workspace…')}</p>}
      {query && !page.loading && !page.error && !page.items.length && <p>{t('No matches.')}</p>}
      {page.next !== null && (
        <button disabled={page.loading} onClick={page.more}>
          {t('Load more matches')}
        </button>
      )}
      {page.truncated && page.next === null && <p>{t('Search limit reached. Narrow your query.')}</p>}
      {page.error && page.next === null && <button onClick={page.retry}>{t('Retry')}</button>}
    </Modal>
  );
}
