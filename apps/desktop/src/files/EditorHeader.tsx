import { useI18n } from '../i18n';
import type { FileContext } from '../bridge/files';
import { modifierKey } from '../bridge/platform';
import { ArrowLeft, Save, X, ExternalLink, RefreshCw } from 'lucide-react';
import { RowMenu } from '../ui/RowMenu';
import { useEffect, useRef } from 'react';
import { IconButton } from '../ui/controls';
import { remotePath, within } from './context';
import { currentFilePath, isText, type FileTab } from './tabs';
import type { FileChange } from './useFiles';

export function EditorHeader({
  tabs: files,
  active,
  context,
  diff,
  onSelect,
  onClose,
  onSave,
  onRefresh,
  onHide,
  onCloseDiff,
  onWindow,
}: {
  tabs: FileTab[];
  active?: FileTab;
  context?: FileContext | null;
  diff: FileChange | null;
  onSelect: (key: string) => void;
  onClose: (key: string) => void;
  onSave: (key: string) => void;
  onRefresh?: () => void;
  onHide: () => void;
  onCloseDiff: () => void;
  onWindow?: (key: string) => void;
}) {
  const { t } = useI18n();
  const path = active && currentFilePath(active);
  const outsideWorkspace = active && context && !within(context.path, remotePath(active.root, active.path));
  const tabs = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const list = tabs.current;
    const selected = list?.querySelector<HTMLElement>('.editor-tab.selected');
    if (!list || !selected) return;
    const bounds = list.getBoundingClientRect();
    const tab = selected.getBoundingClientRect();
    if (tab.left < bounds.left) list.scrollLeft -= bounds.left - tab.left;
    else if (tab.right > bounds.right) list.scrollLeft += tab.right - bounds.right;
  }, [active?.key, diff]);
  return (
    <header className="editor-header" aria-label={t('Editor tabs and actions')}>
      {diff ? (
        <div className="diff-heading">
          <IconButton label={t('Back to editor')} onClick={onCloseDiff}>
            <ArrowLeft size={15} />
          </IconButton>
          <span title={diff.path}>{t('Changes · {path}', { path: diff.path.split('/').at(-1) ?? '' })}</span>
        </div>
      ) : active ? (
        <div className="editor-tabs" ref={tabs} role="tablist" aria-label={t('Open files')}>
          {files.map((buffer) => (
            <RowMenu
              key={buffer.key}
              items={
                onWindow
                  ? [
                      {
                        label: t('Move to New Window'),
                        disabled:
                          buffer.status !== 'ready' ||
                          !!buffer.transferring ||
                          (isText(buffer) && buffer.saving) ||
                          !!buffer.pendingMove,
                        action: () => onWindow(buffer.key),
                      },
                    ]
                  : []
              }
            >
              <div className={`editor-tab ${buffer.key === active.key ? 'selected' : ''}`}>
                <button
                  role="tab"
                  aria-selected={buffer.key === active.key}
                  aria-busy={buffer.status === 'loading'}
                  title={`${buffer.server} · ${currentFilePath(buffer)}`}
                  onClick={() => onSelect(buffer.key)}
                >
                  <span className="tab-name">{buffer.path.split('/').at(-1)}</span>
                  {isText(buffer) && buffer.original !== buffer.text && <span className="dirty-dot" />}
                </button>
                <IconButton
                  label={t('Close {path}', { path: buffer.path })}
                  disabled={buffer.status === 'ready' && !!buffer.transferring}
                  onClick={() => onClose(buffer.key)}
                >
                  <X size={12} />
                </IconButton>
              </div>
            </RowMenu>
          ))}
        </div>
      ) : null}
      <div className="editor-actions">
        {!diff && active && onWindow && (
          <IconButton
            label={t('Move to New Window')}
            disabled={
              active.status !== 'ready' ||
              !!active.transferring ||
              (isText(active) && active.saving) ||
              !!active.pendingMove
            }
            onClick={() => onWindow(active.key)}
          >
            <ExternalLink size={14} />
          </IconButton>
        )}
        {!diff && active && isText(active) && onRefresh && (
          <IconButton label={t('Check for remote file changes')} onClick={onRefresh}>
            <RefreshCw size={14} />
          </IconButton>
        )}
        {active && isText(active) && !diff && (
          <IconButton
            label={t('Save file ({shortcut})', { shortcut: modifierKey + 'S' })}
            disabled={!!active.pendingMove || active.saving || !!active.transferring || active.text === active.original}
            onClick={() => onSave(active.key)}
          >
            <Save size={14} />
          </IconButton>
        )}
        <IconButton label={t('Hide editor')} onClick={onHide}>
          <X size={15} />
        </IconButton>
      </div>
      {!diff && path && (
        <div className="editor-file-path" dir="ltr">
          {path}
        </div>
      )}
      {!diff && active && outsideWorkspace && (
        <div className="editor-external-root" dir="ltr">
          {t('Outside workspace · {root}', { root: active.root })}
        </div>
      )}
    </header>
  );
}
