import { useCallback, useState } from 'react';
import { call } from '../bridge/client';
import { ErrorText, Modal } from '../ui/controls';
import { useWorkspacePages } from './useWorkspacePages';

export function QuickOpen({
  context,
  onOpen,
  onClose,
}: {
  context: string;
  onOpen: (path: string) => void;
  onClose: () => void;
}) {
  const [query, setQuery] = useState('');
  const load = useCallback(
    async (cursor?: string) => {
      const page = await call('file_find', { context, query, cursor });
      return { items: page.paths, next: page.next_cursor, truncated: page.truncated };
    },
    [context, query],
  );
  const page = useWorkspacePages(load, 150);
  return (
    <Modal title="Quick Open" onClose={onClose} className="workspace-tool">
      <form
        onSubmit={(event) => {
          event.preventDefault();
          if (page.items[0]) onOpen(page.items[0]);
        }}
      >
        <label className="field">
          <span>File name or path</span>
          <input autoFocus value={query} onChange={(event) => setQuery(event.target.value)} />
        </label>
      </form>
      <ErrorText message={page.error} />
      <ul className="workspace-results" aria-label="Matching files" aria-busy={page.loading}>
        {page.items.map((path) => (
          <li key={path}>
            <button onClick={() => onOpen(path)}>{path}</button>
          </li>
        ))}
      </ul>
      {page.loading && <p role="status">Finding files…</p>}
      {!page.loading && !page.error && !page.items.length && <p>No matching files.</p>}
      {page.next !== null && (
        <button disabled={page.loading} onClick={page.more}>
          Load more files
        </button>
      )}
      {page.truncated && page.next === null && <p>Search limit reached. Narrow your query.</p>}
      {page.error && page.next === null && <button onClick={page.retry}>Retry</button>}
    </Modal>
  );
}
