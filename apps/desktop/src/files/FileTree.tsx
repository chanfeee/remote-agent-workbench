import { ErrorText } from '../i18n/controls';
import { useI18n } from '../i18n';
import { useEffect, useRef, useState } from 'react';
import { MoveDialog } from './MoveDialog';
import { useFileMoveDrag } from './useFileMoveDrag';
import type { Granted, WorkspaceTarget } from '../bridge/files';
import { useFileDrop } from '../transfers/useFileDrop';

import { ChevronDown, ChevronRight, File, FilePlus2, FolderPlus, RefreshCw } from 'lucide-react';
import type { Entry } from '../bridge/types';
import { navigateTree } from '../navigation/keyboard';
import { Empty, IconButton, Menu, type MenuItem } from '../ui/controls';
import { FolderIcon } from '../ui/FolderIcon';
import { RowMenu } from '../ui/RowMenu';
import { FileTreeSkeleton } from './FileLoading';
import { useFileTree } from './useFileTree';
import { remotePath } from './context';

export function FileTree({
  context,
  server,
  loading,
  error: connectionError,
  onRetry,
  onRefresh,
  collapsed,
  onCollapsed,
  root,
  refresh,
  cacheKey,
  onOpen,
  onWindow,
  onNewSession,
  onCreate,
  onRename,
  onMove,
  onRemove,
  onUpload,
  onDownload,
  onDrop,
  report,
}: {
  context: string | null;
  server: string | null;
  loading: boolean;
  error: string;
  onRetry: () => void;
  onRefresh?: () => void;
  collapsed: boolean;
  onCollapsed: () => void;
  root: string | null;
  refresh: number;
  cacheKey: string;
  onOpen: (path: string) => void;
  onWindow?: (path: string) => void;
  onNewSession: (target: WorkspaceTarget) => void;
  onCreate: (directory: boolean, parent: string) => Promise<boolean>;
  onRename: (entry: Entry) => void;
  onMove: (entry: Entry, parent: string) => Promise<void>;
  onRemove: (entry: Entry) => void;
  onUpload: (parent: string, folder: boolean) => void;
  onDownload: (path: string) => void;
  onDrop: (parent: string, grant: Granted) => Promise<void>;
  report: (error: unknown) => void;
}) {
  const { t } = useI18n();
  const drop = useFileDrop(Boolean(context), onDrop, report);
  const { pages, expanded, states, load, reload, revealed, toggle, reveal } = useFileTree(
    context,
    cacheKey,
    refresh,
    root,
    server,
  );
  const [moving, setMoving] = useState<Entry | null>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const drag = useFileMoveDrag(context, onMove, report);
  useEffect(() => setMoving(null), [context]);
  useEffect(() => {
    if (revealed)
      scroll.current
        ?.querySelector<HTMLElement>(`[data-path="${CSS.escape(revealed)}"]`)
        ?.scrollIntoView({ block: 'nearest' });
  }, [revealed, pages]);
  const create = async (directory: boolean, parent = '') => {
    if (await onCreate(directory, parent)) await reveal(parent);
  };
  const copyPath = (path: string, relative: boolean) => {
    if (root) void navigator.clipboard.writeText(relative ? path : remotePath(root, path)).catch(report);
  };
  const creationItems = (parent: string): MenuItem[] => [
    { label: t('New file…'), action: () => void create(false, parent), disabled: !context },
    { label: t('New folder…'), action: () => void create(true, parent), disabled: !context },
  ];
  const uploadItems = (parent: string): MenuItem[] => [
    { label: t('Upload files…'), action: () => onUpload(parent, false), disabled: !context },
    { label: t('Upload folder…'), action: () => onUpload(parent, true), disabled: !context },
  ];
  const refreshTree = () => {
    reload();
    onRefresh?.();
  };
  const backgroundItems: MenuItem[] = [
    ...creationItems(''),
    ...uploadItems(''),
    { label: t('Refresh'), action: refreshTree, disabled: !context },
  ];
  const branch = (path: string, depth: number): React.ReactNode => {
    const state = states[path];
    return (
      <>
        {state?.status === 'failed' && (
          <div className="tree-load-error" style={{ paddingLeft: 8 + depth * 14 }}>
            <ErrorText message={state.error} />
            <button className="tree-retry" onClick={() => void load(path)}>
              {t('Retry')}
            </button>
          </div>
        )}
        {!pages[path] && state?.status !== 'failed' && <FileTreeSkeleton depth={depth} path={path} />}
        {rows(path, depth)}
        {/* Parent text starts at 48px: row 8 + label 4 + chevron 12 + two gaps 10 + folder 14. */}
        {pages[path]?.entries.length === 0 && state?.status === 'ready' && (
          <div className="tree-hint" style={{ paddingLeft: depth ? 48 + (depth - 1) * 14 : 8 }}>
            {t('This directory is empty.')}
          </div>
        )}
        {pages[path]?.truncated && (
          <div className="tree-hint">{t('Directory listing is limited. Open a subfolder to see more.')}</div>
        )}
      </>
    );
  };
  const rows = (path: string, depth: number): React.ReactNode =>
    pages[path]?.entries.map((entry) => {
      const parent = entry.directory ? entry.path : entry.path.split('/').slice(0, -1).join('/');
      const items: MenuItem[] = [
        ...(entry.directory
          ? [
              {
                label: t('New session'),
                disabled: !context || !server || !root,
                action: () => {
                  if (context && server && root) onNewSession({ server, path: remotePath(root, entry.path) });
                },
              },
            ]
          : []),
        ...(!entry.directory && onWindow
          ? [{ label: t('Open in New Window'), action: () => onWindow(entry.path) }]
          : []),
        { label: t('Copy path'), action: () => copyPath(entry.path, false), disabled: !root },
        { label: t('Copy relative path'), action: () => copyPath(entry.path, true), disabled: !root },
        { label: t('Download…'), action: () => onDownload(entry.path), disabled: entry.symlink },
        ...uploadItems(parent),
        ...(entry.directory ? creationItems(entry.path) : []),
        { label: t('Move to…'), action: () => setMoving(entry) },
        { label: t('Rename…'), action: () => onRename(entry) },
        { label: t('Delete…'), action: () => onRemove(entry), danger: true },
      ];
      return (
        <div className="tree-node" key={entry.path}>
          <RowMenu items={items}>
            <div
              className="tree-row file-row"
              data-path={entry.path}
              data-revealed={entry.path === revealed}
              draggable={!!context}
              onDragStart={(event) => drag.start(event, entry)}
              onDragEnd={drag.end}
              data-move-target={entry.directory && !entry.symlink ? entry.path : undefined}
              data-upload-target={entry.directory && !entry.symlink ? entry.path : parent}
              data-drop-target={entry.directory && (drop.target === entry.path || drag.target === entry.path)}
              style={{ paddingLeft: 8 + depth * 14 }}
            >
              <button
                className="tree-label"
                role="treeitem"
                title={entry.path}
                aria-expanded={entry.directory ? expanded.has(entry.path) : undefined}
                onClick={() => {
                  if (entry.directory) void toggle(entry.path);
                  else onOpen(entry.path);
                }}
              >
                {entry.directory ? (
                  expanded.has(entry.path) ? (
                    <ChevronDown size={12} />
                  ) : (
                    <ChevronRight size={12} />
                  )
                ) : (
                  <span className="tree-indent" />
                )}
                {entry.directory ? <FolderIcon expanded={expanded.has(entry.path)} /> : <File size={14} />}
                <span>{entry.name}</span>
                {states[entry.path]?.status === 'loading' && pages[entry.path] && expanded.has(entry.path) && (
                  <RefreshCw className="spinning" size={12} aria-label={t('Refreshing directory')} />
                )}
              </button>
              <Menu label={t('More actions')} items={items} />
            </div>
          </RowMenu>
          {entry.directory && expanded.has(entry.path) && branch(entry.path, depth + 1)}
        </div>
      );
    });
  return (
    <>
      {moving && context && root && (
        <MoveDialog context={context} root={root} entry={moving} onMove={onMove} onClose={() => setMoving(null)} />
      )}
      <RowMenu items={backgroundItems} className="tree-context-area">
        <section
          ref={drop.area}
          className="file-tree"
          aria-label={t('Remote files')}
          data-server={server}
          data-dropping={drop.target !== null || drag.target !== null}
        >
          {drag.target !== null && (
            <div className="file-drop-hint" role="status">
              {t('Move to')} {drag.target || root}
            </div>
          )}
          {drop.target !== null && (
            <div className="file-drop-hint" role="status">
              {context
                ? t('Upload to {path}', { path: drop.target || root || t('workspace') })
                : t('Files are not ready for uploads yet')}
            </div>
          )}
          <div className="section-heading">
            <button className="section-title" aria-expanded={!collapsed} onClick={onCollapsed}>
              {collapsed ? <ChevronRight size={12} /> : <ChevronDown size={12} />}
              {t('Files')}
            </button>
            <div className="spacer" />
            <IconButton label={t('New file')} disabled={!context} onClick={() => void create(false)}>
              <FilePlus2 size={14} />
            </IconButton>
            <IconButton label={t('New folder')} disabled={!context} onClick={() => void create(true)}>
              <FolderPlus size={14} />
            </IconButton>
            <IconButton label={t('Refresh files')} disabled={!context} onClick={refreshTree}>
              <RefreshCw size={14} className={states['']?.status === 'loading' ? 'spinning' : undefined} />
            </IconButton>
          </div>
          {!collapsed && (
            <>
              <div className="workspace-path" title={root ?? ''}>
                {root ?? t('No location selected')}
              </div>
              <div
                ref={scroll}
                className="tree-scroll"
                onDragOver={drag.over}
                onDragLeave={drag.leave}
                onDrop={drag.drop}
                role="tree"
                aria-label={t('Files')}
                onKeyDown={navigateTree}
              >
                <ErrorText message={connectionError} />
                {connectionError && (
                  <button className="tree-retry" onClick={onRetry}>
                    {t('Retry')}
                  </button>
                )}
                {loading && !context && <FileTreeSkeleton />}
                {context ? (
                  branch('', 0)
                ) : loading || connectionError ? null : (
                  <Empty title={t('Choose a server or workspace')} detail={t('Its remote files appear here.')} />
                )}
              </div>
            </>
          )}
        </section>
      </RowMenu>
    </>
  );
}
