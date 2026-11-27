import { useCallback, useState } from 'react';
import { call } from '../bridge/client';
import { ErrorText, Modal } from '../ui/controls';
import { useWorkspacePages } from './useWorkspacePages';

export function WorkspaceSearch({
  context,
  onOpen,
  onClose,
}: {
  context: string;
  onOpen: (path: string) => void;
  onClose: () => void;
}) {
  const [query, setQuery] = useState('');
  const [glob, setGlob] = useState('');
  const [caseSensitive, setCaseSensitive] = useState(false);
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
    <Modal title="Workspace Search" onClose={onClose} wide className="workspace-tool">
      <div className="workspace-search-fields">
        <label className="field">
          <span>Search text</span>
          <input autoFocus value={query} onChange={(event) => setQuery(event.target.value)} />
        </label>
        <label className="field">
          <span>File glob</span>
          <input placeholder="*.rs" value={glob} onChange={(event) => setGlob(event.target.value)} />
        </label>
        <label className="workspace-case">
          <input type="checkbox" checked={caseSensitive} onChange={(event) => setCaseSensitive(event.target.checked)} />
          Match case
        </label>
      </div>
      <ErrorText message={page.error} />
      <ul className="workspace-results" aria-label="Text matches" aria-busy={!!query && page.loading}>
        {page.items.map((match, index) => (
          <li key={index}>
            <button onClick={() => onOpen(match.path)}>
              <strong>
                {match.path}:{match.line}:{match.column}
              </strong>
              <code>{match.text}</code>
            </button>
          </li>
        ))}
      </ul>
      {query && page.loading && <p role="status">Searching workspace…</p>}
      {query && !page.loading && !page.error && !page.items.length && <p>No matches.</p>}
      {page.next !== null && (
        <button disabled={page.loading} onClick={page.more}>
          Load more matches
        </button>
      )}
      {page.truncated && page.next === null && <p>Search limit reached. Narrow your query.</p>}
      {page.error && page.next === null && <button onClick={page.retry}>Retry</button>}
    </Modal>
  );
}
