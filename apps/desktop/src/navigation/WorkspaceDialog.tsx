import { ErrorText } from '../i18n/controls';
import { useI18n, type LocalizableText } from '../i18n';
import { ArrowUp, ChevronRight, Folder, FolderPlus } from 'lucide-react';
import { useState } from 'react';
import { failure } from '../bridge/client';
import type { DirectoryPage, Server, Workspace } from '../bridge/types';
import { Modal } from '../ui/controls';
import { NewWorkspaceFolder } from './NewWorkspaceFolder';
import { useDirectoryBrowser } from './useDirectoryBrowser';

interface RepositoryOptions {
  servers: Server[];
  workspaces: Workspace[];
  focusServer?: boolean;
  onServerChange: (id: string) => void;
  onUseCurrent?: () => void;
}

export function WorkspaceDialog({
  server,
  initialPath = '/',
  repository,
  onClose,
  onOpen,
}: {
  server: Server;
  initialPath?: string;
  repository?: RepositoryOptions;
  onClose: () => void;
  onOpen: (server: string, path: string) => Promise<unknown>;
}) {
  const { t } = useI18n();
  const [path, setPath] = useState(initialPath);
  const [page, setPage] = useState<{ path: string; contents: DirectoryPage } | null>(null);
  const [error, setError] = useState<LocalizableText>('');
  const browser = useDirectoryBrowser(server.name, (error) => setError(failure(error).message));
  const [pending, setPending] = useState<'browse' | 'create' | 'open' | null>(null);
  const [creating, setCreating] = useState(false);
  const busy = pending !== null;
  const listed = page?.path === path ? page.contents : null;
  const browse = async (next: string) => {
    if (busy) return;
    setPending('browse');
    setError('');
    setCreating(false);
    setPath(next);
    setPage(null);
    try {
      const contents = await browser.list(next);
      setPage({ path: next, contents });
    } catch (error) {
      setError(failure(error).message);
    } finally {
      setPending(null);
    }
  };
  const create = async (name: string) => {
    if (busy || !listed) return;
    setPending('create');
    setError('');
    try {
      const created = await browser.create(path, name);
      setCreating(false);
      setPath(created);
      setPage(null);
      try {
        const contents = await browser.list(created);
        setPage({ path: created, contents });
      } catch (error) {
        setError({
          key: 'Folder created, but it could not be listed. {error}',
          vars: { error: failure(error).message },
        });
      }
    } finally {
      setPending(null);
    }
  };
  const directories = listed?.entries.filter((entry) => entry.directory && (!repository || !entry.symlink));
  return (
    <Modal
      closeLabel={t('Close')}
      title={t(repository ? 'Choose Git repository · {server}' : 'Add workspace · {server}', {
        server: server.name,
      })}
      description={t(
        repository
          ? 'Choose a folder on a configured server to inspect its Git changes.'
          : 'Choose a directory on this server, or browse to create a new folder.',
      )}
      onClose={() => {
        if (pending !== 'create' && pending !== 'open') onClose();
      }}
      className="workspace-dialog"
    >
      {repository && (
        <>
          <label className="field">
            <span>{t('Repository server')}</span>
            <select
              autoFocus={repository.focusServer}
              value={server.id}
              onChange={(event) => repository.onServerChange(event.target.value)}
            >
              {repository.servers.map((entry) => (
                <option key={entry.id} value={entry.id}>
                  {entry.name}
                </option>
              ))}
            </select>
          </label>
          {repository.workspaces.length > 0 && (
            <div className="directory-picker" aria-label={t('Saved workspaces')}>
              {repository.workspaces.map((workspace) => (
                <button
                  className="picker-row"
                  disabled={busy}
                  key={workspace.path}
                  onClick={() => {
                    setPath(workspace.path);
                    setPage(null);
                    setError('');
                  }}
                >
                  <Folder size={14} aria-hidden="true" />
                  <span title={workspace.path}>{workspace.path}</span>
                </button>
              ))}
            </div>
          )}
        </>
      )}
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
              autoFocus={!repository?.focusServer}
              required
              disabled={busy || creating}
              value={path}
              onChange={(event) => {
                setPath(event.target.value);
                setPage(null);
                setError('');
              }}
              placeholder="/workspace/project"
            />
            <button disabled={busy || creating || !path.startsWith('/')}>
              {pending === 'browse' ? t('Browsing…') : t('Browse')}
            </button>
          </div>
        </label>
      </form>
      {listed && (
        <>
          <div className="directory-toolbar">
            <button
              disabled={busy || creating || /^\/+$/u.test(path)}
              onClick={() => void browse(path.replace(/\/+$/, '').split('/').slice(0, -1).join('/') || '/')}
            >
              <ArrowUp size={14} />
              {t('Parent directory')}
            </button>
            {!repository && (
              <button
                disabled={busy || creating}
                onClick={() => {
                  setCreating(true);
                  setError('');
                }}
              >
                <FolderPlus size={14} />
                {t('New folder')}
              </button>
            )}
          </div>
          {creating && (
            <NewWorkspaceFolder parent={path} busy={busy} onCreate={create} onCancel={() => setCreating(false)} />
          )}
          <div className="directory-picker" aria-label={t('Remote folders')} aria-busy={busy}>
            {directories?.map((entry) => (
              <button
                className="picker-row"
                key={entry.path}
                disabled={busy || creating}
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
      <ErrorText message={error} />
      <div className="actions">
        {repository?.onUseCurrent && (
          <button disabled={busy} onClick={repository.onUseCurrent}>
            {t('Use current directory')}
          </button>
        )}
        <button disabled={pending === 'create' || pending === 'open'} onClick={onClose}>
          {t('Cancel')}
        </button>
        <button
          className="primary"
          disabled={busy || creating || !path.startsWith('/')}
          onClick={() => {
            setPending('open');
            setError('');
            void onOpen(server.name, path)
              .then(onClose)
              .catch((error) => setError(failure(error).message))
              .finally(() => setPending(null));
          }}
        >
          {pending === 'open' ? t('Opening…') : t(repository ? 'Use this repository' : 'Open workspace')}
        </button>
      </div>
    </Modal>
  );
}
