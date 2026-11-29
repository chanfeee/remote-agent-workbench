import { ErrorText } from '../i18n/controls';
import { useI18n } from '../i18n';
import { useCallback, useState } from 'react';
import { call } from '../bridge/client';
import { Modal } from '../ui/controls';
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
  const { t } = useI18n();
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
    <Modal closeLabel={t('Close')} title={t('Quick Open')} onClose={onClose} className="workspace-tool">
      <form
        onSubmit={(event) => {
          event.preventDefault();
          if (page.items[0]) onOpen(page.items[0]);
        }}
      >
        <label className="field">
          <span>{t('File name or path')}</span>
          <input autoFocus value={query} onChange={(event) => setQuery(event.target.value)} />
        </label>
      </form>
      <ErrorText message={page.error} />
      <ul className="workspace-results" aria-label={t('Matching files')} aria-busy={page.loading}>
        {page.items.map((path) => (
          <li key={path}>
            <button onClick={() => onOpen(path)}>{path}</button>
          </li>
        ))}
      </ul>
      {page.loading && <p role="status">{t('Finding files…')}</p>}
      {!page.loading && !page.error && !page.items.length && <p>{t('No matching files.')}</p>}
      {page.next !== null && (
        <button disabled={page.loading} onClick={page.more}>
          {t('Load more files')}
        </button>
      )}
      {page.truncated && page.next === null && <p>{t('Search limit reached. Narrow your query.')}</p>}
      {page.error && page.next === null && <button onClick={page.retry}>{t('Retry')}</button>}
    </Modal>
  );
}
