import { ErrorText } from '../i18n/controls';
import { useI18n } from '../i18n';
import { FolderOpen, GitBranch, RefreshCw, X } from 'lucide-react';
import { useCallback, useEffect, useState } from 'react';
import { call, failure } from '../bridge/client';
import type { FileContext, GitStatusEntry, GitStatusReport } from '../bridge/files';
import { IconButton } from '../ui/controls';
import { ChangeView } from './ChangeView';
import { useWorkspacePages } from './useWorkspacePages';
import './git-changes.css';

const groups = ['Staged', 'Working tree', 'Untracked'] as const;
type Group = (typeof groups)[number];
export interface GitSelection {
  context: FileContext;
  file: GitStatusEntry;
  group: Group;
}

export function GitPatch({
  selection,
  onOpen,
  onClose,
}: {
  selection: GitSelection;
  onOpen?: (context: FileContext, path: string) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const { context, file, group } = selection;
  const { path, status } = file;
  const staged = group === 'Staged';
  const load = useCallback(
    async (cursor?: number) => {
      const page = await call('file_git_diff', { context: context.id, path, staged, cursor });
      return { items: [page.diff], next: page.next_cursor, truncated: page.truncated };
    },
    [context.id, path, staged],
  );
  const page = useWorkspacePages(load);
  return (
    <section className="git-patch" aria-label={t('Git diff')}>
      <div className="git-patch-heading">
        <div className="git-location">
          <strong title={path}>{path}</strong>
          <small>{t(group)}</small>
        </div>
        {onOpen && !status.includes('D') && <button onClick={() => onOpen(context, path)}>{t('Open file')}</button>}
        <IconButton label={t('Close Git diff')} onClick={onClose}>
          <X size={16} />
        </IconButton>
      </div>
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
    </section>
  );
}

export function GitChanges({
  context,
  path,
  busy,
  connectionError,
  selected,
  onSelect,
  onChoose,
  onReconnect,
  onClose,
}: {
  context: FileContext | null;
  path?: string;
  busy: boolean;
  connectionError: string;
  selected: GitSelection | null;
  onSelect: (selection: GitSelection | null) => void;
  onChoose: () => void;
  onReconnect: () => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [attempt, setAttempt] = useState(0);
  const [report, setReport] = useState<GitStatusReport>();
  const [error, setError] = useState('');
  const contextId = context?.id;
  useEffect(() => {
    if (!contextId) return;
    let active = true;
    void call('file_git_status', { context: contextId }).then(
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
  }, [contextId, attempt]);
  const refresh = () => {
    onSelect(null);
    setReport(undefined);
    setError('');
    setAttempt((value) => value + 1);
  };
  const entries = {
    Staged: report?.entries.filter((file) => file.staged) ?? [],
    'Working tree': report?.entries.filter((file) => file.unstaged && file.status !== '??') ?? [],
    Untracked: report?.entries.filter((file) => file.status === '??') ?? [],
  };
  return (
    <section className="git-sidebar" aria-label={t('Workspace Git Changes')}>
      <header className="git-sidebar-heading">
        <h2>{t('Git Changes')}</h2>
        <IconButton label={t('Choose Git repository')} onClick={onChoose}>
          <FolderOpen size={16} />
        </IconButton>
        <IconButton label={t('Refresh Git status')} disabled={!context || (!report && !error)} onClick={refresh}>
          <RefreshCw size={15} />
        </IconButton>
        <IconButton label={t('Close Git changes')} onClick={onClose}>
          <X size={16} />
        </IconButton>
      </header>
      {path && (
        <div className="git-location">
          {report?.branch && (
            <strong title={report.branch}>
              <GitBranch size={13} />
              {report.branch}
            </strong>
          )}
          <small title={path}>{path}</small>
        </div>
      )}
      <ErrorText message={connectionError || error} />
      {connectionError && (
        <button className="git-retry" onClick={onReconnect}>
          {t('Retry')}
        </button>
      )}
      {(busy || (context && !report && !error)) && <p role="status">{t('Loading Git status…')}</p>}
      {!path && <p>{t('Choose a Git repository on this server.')}</p>}
      {report && !report.available && <p>{t('Git is unavailable for this directory.')}</p>}
      {report?.available && report.entries.length === 0 && <p>{t('No workspace changes.')}</p>}
      {report?.truncated && <p>{t('Git status limit reached.')}</p>}
      {context && report?.available && (
        <div className="git-files">
          {groups.map((group) => (
            <section key={group} aria-label={t(group)}>
              <h3>
                {t(group)} <span>{entries[group].length}</span>
              </h3>
              <ul>
                {entries[group].map((file) => (
                  <li key={file.path}>
                    <button
                      title={file.path}
                      aria-pressed={selected?.file.path === file.path && selected.group === group}
                      onClick={() => onSelect({ context, file, group })}
                    >
                      <span className="git-status-code">{file.status.trim()}</span> <span>{file.path}</span>
                    </button>
                  </li>
                ))}
              </ul>
            </section>
          ))}
        </div>
      )}
    </section>
  );
}
