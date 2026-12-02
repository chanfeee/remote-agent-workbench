import { ErrorText } from '../i18n/controls';
import { useI18n, type LocalizableText } from '../i18n';
import { ArrowUp, ChevronRight, Folder, X } from 'lucide-react';
import { useRef, useState } from 'react';
import { call, failure, operationId } from '../bridge/client';
import type { GitWorktreeResult } from '../bridge/files';
import type { DirectoryPage } from '../bridge/types';
import { IconButton, Modal } from '../ui/controls';
import { useDirectoryBrowser } from './useDirectoryBrowser';

export interface WorktreeSource {
  sessionId: string;
  server: string;
  initialParent: string;
}

export function WorktreeDialog({
  sessionId,
  server,
  initialParent,
  onClose,
  onCreated,
}: WorktreeSource & {
  onClose: () => void;
  onCreated: (worktree: GitWorktreeResult) => void;
}) {
  const { t } = useI18n();
  const [path, setPath] = useState(initialParent);
  const [name, setName] = useState('');
  const [page, setPage] = useState<{ path: string; contents: DirectoryPage } | null>(null);
  const [error, setError] = useState<LocalizableText>('');
  const [pending, setPending] = useState<'browse' | 'create' | null>(null);
  const operationPending = useRef(false);
  const browser = useDirectoryBrowser(server, (error) => setError(failure(error).message));
  const busy = pending !== null;
  const listed = page?.path === path ? page.contents : null;
  const validName = Boolean(name.trim()) && name !== '.' && name !== '..' && !/[/\\\x00-\x1f\x7f-\x9f]/u.test(name);

  const browse = async (next: string) => {
    if (operationPending.current || !next.startsWith('/')) return;
    operationPending.current = true;
    setPending('browse');
    setPath(next);
    setPage(null);
    setError('');
    try {
      const contents = await browser.list(next);
      setPage({ path: next, contents });
    } catch (error) {
      setError(failure(error).message);
    } finally {
      operationPending.current = false;
      setPending(null);
    }
  };

  const create = async () => {
    if (operationPending.current || !listed || !validName) return;
    operationPending.current = true;
    setPending('create');
    setError('');
    try {
      const browserId = await browser.getId();
      const worktree = await call('file_git_worktree_add', {
        operationId: operationId(),
        sessionId,
        browser: browserId,
        parent: path,
        name,
      });
      onCreated(worktree);
      onClose();
    } catch (error) {
      setError(failure(error).message);
    } finally {
      operationPending.current = false;
      setPending(null);
    }
  };

  const directories = listed?.entries.filter((entry) => entry.directory);
  return (
    <Modal
      closeLabel={t('Close')}
      closeDisabled={busy}
      title={t('Create worktree · {server}', { server })}
      description={t('Choose a remote parent folder outside the source worktree, then enter a new folder name.')}
      onClose={onClose}
      className="workspace-dialog worktree-dialog"
    >
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void browse(path);
        }}
      >
        <label className="field">
          <span>{t('Remote directory')}</span>
          <div className="path-input">
            <input
              autoFocus
              required
              disabled={busy}
              value={path}
              onChange={(event) => {
                setPath(event.target.value);
                setPage(null);
                setError('');
              }}
              placeholder="/workspace/project"
            />
            <button disabled={busy || !path.startsWith('/')}>
              {pending === 'browse' ? t('Browsing…') : t('Browse')}
            </button>
          </div>
        </label>
      </form>
      {listed && (
        <>
          <div className="directory-toolbar">
            <button
              disabled={busy || /^\/+$/u.test(path)}
              onClick={() => void browse(path.replace(/\/+$/, '').split('/').slice(0, -1).join('/') || '/')}
            >
              <ArrowUp size={14} />
              {t('Parent directory')}
            </button>
          </div>
          <div className="directory-picker" aria-label={t('Remote folders')} aria-busy={busy}>
            {directories?.map((entry) => (
              <button
                type="button"
                className="picker-row"
                key={entry.path}
                disabled={busy}
                onClick={() => void browse(`${path.replace(/\/+$/, '')}/${entry.name}`)}
              >
                <Folder size={14} />
                <span title={entry.name}>{entry.name}</span>
                <ChevronRight size={14} />
              </button>
            ))}
            {directories?.length === 0 && <div className="tree-hint">{t('No folders in this directory.')}</div>}
            {listed.truncated && <small>{t('More entries are available. Enter a path directly.')}</small>}
          </div>
        </>
      )}
      <label className="field worktree-name">
        <span>{t('Worktree folder name')}</span>
        <input
          required
          value={name}
          disabled={busy}
          onChange={(event) => {
            setName(event.target.value);
            setError('');
          }}
          placeholder="feature-name"
        />
      </label>
      <p className="muted worktree-hint">{t('Choose a new folder name. Existing paths are never overwritten.')}</p>
      <ErrorText message={error} />
      <div className="actions">
        <button disabled={busy} onClick={onClose}>
          {t('Cancel')}
        </button>
        <button className="primary" disabled={busy || !listed || !validName} onClick={() => void create()}>
          {pending === 'create' ? t('Creating worktree…') : t('Create worktree')}
        </button>
      </div>
    </Modal>
  );
}

export function WorktreeNotice({
  result,
  onDismiss,
  className,
}: {
  result: GitWorktreeResult | null;
  onDismiss: () => void;
  className: string;
}) {
  const { t } = useI18n();
  if (!result) return null;
  const source = [result.source_path, result.head_commit].filter(Boolean).join(' · ');
  return (
    <div className={className} role="status">
      <span>
        {t('Detached worktree created at {path}', { path: result.path })}
        {source && (
          <>
            <br />
            {t('Source · {source}', { source })}
          </>
        )}
      </span>
      <IconButton label={t('Dismiss notice')} onClick={onDismiss}>
        <X size={14} />
      </IconButton>
    </div>
  );
}
