import { ErrorText } from '../i18n/controls';
import { useI18n } from '../i18n';
import { useCallback, useEffect, useState } from 'react';
import { call, failure } from '../bridge/client';
import type { GitStatusEntry, GitStatusReport } from '../bridge/files';
import { Modal } from '../ui/controls';
import { ChangeView } from './ChangeView';
import { useWorkspacePages } from './useWorkspacePages';

interface Selection {
  file: GitStatusEntry;
  staged: boolean;
}

function GitPatch({
  context,
  selection,
  onOpen,
}: {
  context: string;
  selection: Selection;
  onOpen: (path: string) => void;
}) {
  const { t } = useI18n();
  const { file, staged } = selection;
  const { path, status } = file;
  const load = useCallback(
    async (cursor?: number) => {
      const page = await call('file_git_diff', { context, path, staged, cursor });
      return { items: [page.diff], next: page.next_cursor, truncated: page.truncated };
    },
    [context, path, staged],
  );
  const page = useWorkspacePages(load);
  return (
    <div className="workspace-git-patch">
      {!status.includes('D') && <button onClick={() => onOpen(path)}>{t('Open file')}</button>}
      <ErrorText message={page.error} />
      {page.items.length > 0 && <ChangeView diff={page.items.join('')} source="git" />}
      {page.loading && <p role="status">{t('Loading Git diff…')}</p>}
      {page.next !== null && (
        <button disabled={page.loading} onClick={page.more}>
          {t('Load more diff')}
        </button>
      )}
      {page.truncated && page.next === null && <p>{t('Git diff limit reached.')}</p>}
      {page.error && page.next === null && <button onClick={page.retry}>{t('Retry')}</button>}
    </div>
  );
}

export function GitChanges({
  context,
  onOpen,
  onClose,
}: {
  context: string;
  onOpen: (path: string) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [attempt, setAttempt] = useState(0);
  const [report, setReport] = useState<GitStatusReport>();
  const [error, setError] = useState('');
  const [selected, setSelected] = useState<Selection>();
  useEffect(() => {
    let active = true;
    void call('file_git_status', { context }).then(
      (value) => {
        if (active) setReport(value);
      },
      (error) => {
        if (active) setError(failure(error).message);
      },
    );
    return () => {
      active = false;
    };
  }, [context, attempt]);
  const refresh = () => {
    setSelected(undefined);
    setReport(undefined);
    setError('');
    setAttempt((value) => value + 1);
  };
  const entry = (file: GitStatusEntry, staged: boolean) => (
    <li key={file.path}>
      <button
        aria-pressed={selected?.file.path === file.path && selected.staged === staged}
        onClick={() => (file.status === '??' ? onOpen(file.path) : setSelected({ file, staged }))}
      >
        <span className="git-status-code">{file.status.trim()}</span> {file.path}
      </button>
    </li>
  );
  return (
    <Modal closeLabel={t('Close')} title={t('Workspace Git Changes')} onClose={onClose} wide className="workspace-tool">
      <div className="workspace-git-heading">
        {report?.branch && <strong>{report.branch}</strong>}
        <button onClick={refresh} disabled={!report && !error}>
          {t('Refresh Git status')}
        </button>
      </div>
      <ErrorText message={error} />
      {!report && !error && <p role="status">{t('Loading Git status…')}</p>}
      {report && !report.available && <p>{t('Git is unavailable for this workspace.')}</p>}
      {report?.available && report.entries.length === 0 && <p>{t('No workspace changes.')}</p>}
      {report?.truncated && <p>{t('Git status limit reached.')}</p>}
      {!!report?.entries.length && (
        <div className="workspace-git">
          <div className="workspace-git-files">
            {([true, false] as const).map((staged) => {
              const entries = report.entries.filter((file) => (staged ? file.staged : file.unstaged));
              return (
                <section key={String(staged)}>
                  <h3>{staged ? t('Staged') : t('Working tree')}</h3>
                  <ul className="workspace-results">{entries.map((file) => entry(file, staged))}</ul>
                </section>
              );
            })}
          </div>
          {selected && <GitPatch context={context} selection={selected} onOpen={onOpen} />}
        </div>
      )}
    </Modal>
  );
}
