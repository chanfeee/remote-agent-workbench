import { ErrorText } from '../i18n/controls';
import { useI18n } from '../i18n';
import { useDeferredValue, useMemo, useState } from 'react';
import { parseDelimited } from './delimited';
import type { Buffer } from './tabs';

const PAGE_SIZE = 100;
export default function TablePreview({ file }: { file: Buffer }) {
  const { t } = useI18n();
  const [query, setQuery] = useState('');
  const [page, setPage] = useState(0);
  const source = useDeferredValue(file.text);
  const table = useMemo(() => {
    try {
      const [header = [], ...rows] = parseDelimited(source, /\.tsv$/i.test(file.path) ? '\t' : ',');
      const width = rows.reduce((width, row) => Math.max(width, row.length), header.length);
      const columns = Array.from({ length: width }, (_, index) => header[index]);
      return { columns, rows, error: '' };
    } catch (error) {
      if (!(error instanceof Error)) throw error;
      return { columns: [], rows: [], error: error.message };
    }
  }, [file.path, source]);
  const search = query.toLowerCase();
  const rows = useMemo(
    () => (search ? table.rows.filter((row) => row.some((value) => value.toLowerCase().includes(search))) : table.rows),
    [table, search],
  );
  const current = Math.min(page, Math.max(0, Math.ceil(rows.length / PAGE_SIZE) - 1));
  const start = current * PAGE_SIZE;
  return (
    <section className="file-preview" aria-label={t('Delimited table preview')}>
      <div className="preview-toolbar">
        <input
          type="search"
          aria-label={t('Filter rows')}
          placeholder={t('Filter rows')}
          value={query}
          onChange={(event) => {
            setQuery(event.target.value);
            setPage(0);
          }}
        />
        <span className="spacer" />
        <button disabled={current === 0} onClick={() => setPage(current - 1)}>
          {t('Previous')}
        </button>
        <span role="status">
          {rows.length
            ? t('{start}–{end} of {total}', {
                start: start + 1,
                end: Math.min(start + PAGE_SIZE, rows.length),
                total: rows.length,
              })
            : t('0 rows')}
        </span>
        <button disabled={start + PAGE_SIZE >= rows.length} onClick={() => setPage(current + 1)}>
          {t('Next')}
        </button>
      </div>
      {table.error ? (
        <ErrorText message={table.error} />
      ) : (
        <div className="table-viewport">
          <table>
            <thead>
              <tr>
                {table.columns.map((label, index) => (
                  <th key={index} scope="col">
                    {label || t('Column {count}', { count: index + 1 })}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.slice(start, start + PAGE_SIZE).map((row, index) => (
                <tr key={start + index}>
                  {table.columns.map((_, column) => (
                    <td key={column}>{row[column] ?? ''}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}
