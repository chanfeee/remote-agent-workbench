import { ErrorText } from '../i18n/controls';
import { useI18n } from '../i18n';
import { useDeferredValue, useMemo } from 'react';
import { MarkdownPreview } from './MarkdownPreview';
import type { RemoteFileTarget } from './links';
import { parseNotebook } from './notebook';
import type { Buffer } from './tabs';

export default function NotebookPreview({
  file,
  onOpenFile,
  report,
}: {
  file: Buffer;
  onOpenFile: (target: RemoteFileTarget) => Promise<void>;
  report: (error: unknown) => void;
}) {
  const { t } = useI18n();
  const source = useDeferredValue(file.text);
  const notebook = useMemo(() => {
    try {
      return { cells: parseNotebook(source), error: '' };
    } catch (error) {
      if (!(error instanceof Error)) throw error;
      return { cells: [], error: error.message };
    }
  }, [source]);
  return (
    <section className="notebook-preview" aria-label={t('Notebook preview')}>
      <ErrorText message={notebook.error} />
      {notebook.cells.map((cell, index) => (
        <div className="notebook-cell" key={index}>
          {cell.kind === 'markdown' ? (
            <MarkdownPreview file={{ ...file, text: cell.source }} onOpenFile={onOpenFile} report={report} />
          ) : (
            <>
              {cell.kind === 'code' && <small>In [{cell.execution ?? ' '}]</small>}
              <pre>
                <code>{cell.source}</code>
              </pre>
              {cell.outputs.map((output, index) =>
                output.kind === 'image' ? (
                  <img key={index} src={output.src} alt={t('Notebook cell output')} loading="lazy" />
                ) : (
                  <pre key={index}>{output.text}</pre>
                ),
              )}
            </>
          )}
        </div>
      ))}
    </section>
  );
}
