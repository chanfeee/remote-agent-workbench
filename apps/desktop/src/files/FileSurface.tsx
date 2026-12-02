import { useLocalizedDialog, ErrorText } from '../i18n/controls';
import { useI18n } from '../i18n';
import { lazy, Suspense, useCallback, useEffect, useState } from 'react';
import type { EditorView, MarkdownMode, PreviewView } from '../bridge/editor';
import { call, failure } from '../bridge/client';
import { captureView } from './editorView';
import { EditorSkeleton } from './FileLoading';
import { MarkdownPreview } from './MarkdownPreview';
import type { RemoteFileTarget } from './links';
import LogTailPreview from './LogTailPreview';
import { isMarkdown, scientificPreview } from './preview';
import { isText, type ReadyFile } from './tabs';
import { ResizeHandle } from '../ui/ResizeHandle';
import { Download, RotateCw } from 'lucide-react';
import { IconButton } from '../ui/controls';
import './preview.css';

export function loadEditorSurface() {
  return import('./EditorSurface');
}

const EditorSurface = lazy(loadEditorSurface);
const ConflictModal = lazy(() => loadEditorSurface().then((module) => ({ default: module.ConflictModal })));
const ImagePreview = lazy(() => import('./ImagePreview'));
const NotebookPreview = lazy(() => import('./NotebookPreview'));
const TablePreview = lazy(() => import('./TablePreview'));
const PdfPreview = lazy(() => import('./PdfPreview'));

export default function FileSurface({
  active,
  dark,
  onSave,
  onRetry,
  onChange,
  onLocationRevealed,
  onDismissConflict,
  onDiscardConflict,
  onMode,
  onPreviewView,
  onOpenFile,
}: {
  active: ReadyFile;
  dark: boolean;
  onSave: (key: string, resolve?: boolean) => void;
  onRetry: (key: string) => void;
  onChange: (key: string, text: string) => void;
  onLocationRevealed?: (key: string) => void;
  onDismissConflict: (key: string) => void;
  onDiscardConflict: (key: string) => void;
  onMode: (key: string, mode: MarkdownMode, view?: EditorView) => void;
  onPreviewView: (key: string, view: PreviewView) => void;
  onOpenFile: (target: RemoteFileTarget) => Promise<void>;
}) {
  const { t } = useI18n();
  const [error, setError] = useState('');
  const [compare, setCompare] = useState(false);
  const dialog = useLocalizedDialog();
  const [sourceWidth, setSourceWidth] = useState<number | null>(null);
  const [panes, setPanes] = useState<HTMLDivElement | null>(null);
  const [width, setWidth] = useState(0);
  useEffect(() => {
    if (!panes) return;
    const observer = new ResizeObserver(([entry]) => setWidth(entry.contentRect.width));
    observer.observe(panes);
    return () => observer.disconnect();
  }, [panes]);
  const report = useCallback((error: unknown) => setError(failure(error).message), []);
  const editable = isText(active);
  const markdown = editable && isMarkdown(active.path);
  const scientific = editable ? scientificPreview(active.path) : null;
  const mode = editable ? (active.mode ?? (scientific ? 'preview' : 'edit')) : 'preview';
  const sourceVisible = (!markdown && !scientific) || mode !== 'preview';
  const reload = async () => {
    if (
      await dialog.ask({
        title: 'Reload remote version?',
        message: 'Reloading discards your unsaved edits.',
        choices: ['Reload'],
      })
    ) {
      onDiscardConflict(active.key);
    }
  };
  const actions = (
    <>
      {'preview' in active && (
        <IconButton label={t('Reload preview')} disabled={!!active.transferring} onClick={() => onRetry(active.key)}>
          <RotateCw size={14} />
        </IconButton>
      )}
      <IconButton
        label={t('Download file')}
        disabled={!active.context || !!active.transferring || !!active.pendingMove}
        onClick={() => {
          void call('transfer_download', { context: active.context, source: active.path })
            .then((task) => {
              if (task) return call('transfer_run', { id: task.id });
            })
            .catch(report);
        }}
      >
        <Download size={14} />
      </IconButton>
    </>
  );
  return (
    <div className="file-surface">
      {(error || active.locationError) && <ErrorText message={error || active.locationError} />}
      {editable && active.refreshError && <ErrorText message={active.refreshError} />}
      {editable && active.remoteChange && (
        <div className="editor-status remote-change" role="status">
          <span>{t('Changed remotely')}</span>
          <button
            disabled={active.saving || !!active.pendingMove || !!active.transferring}
            onClick={() => void reload()}
          >
            {t('Reload')}
          </button>
          <button onClick={() => setCompare(true)}>{t('Compare')}</button>
        </div>
      )}
      {dialog.dialog}
      {(markdown || scientific) && (
        <div className="preview-toolbar" role="group" aria-label={t('File view')}>
          {(['edit', 'preview', ...(markdown ? ['split' as const] : [])] as const).map((choice) => (
            <button
              key={choice}
              aria-pressed={mode === choice}
              disabled={!!active.transferring}
              onClick={() => onMode(active.key, choice, captureView(active.key))}
            >
              {choice === 'edit' ? t('Edit') : choice === 'preview' ? t('Preview') : t('Split')}
            </button>
          ))}
        </div>
      )}
      <Suspense fallback={<EditorSkeleton />}>
        {editable && compare && active.remoteChange && (!active.conflict || !sourceVisible) && (
          <ConflictModal
            active={active}
            remote={active.remoteChange.text}
            dark={dark}
            onClose={() => setCompare(false)}
            onDiscard={() => {
              setCompare(false);
              onDiscardConflict(active.key);
            }}
            onSave={() => {
              setCompare(false);
              onSave(active.key, true);
            }}
          />
        )}
        {'tail' in active ? (
          <LogTailPreview key={active.key} file={active} actions={actions} />
        ) : 'preview' in active ? (
          active.preview.format === 'pdf' ? (
            <PdfPreview file={active} actions={actions} onView={(view) => onPreviewView(active.key, view)} />
          ) : (
            <ImagePreview file={active} actions={actions} onView={(view) => onPreviewView(active.key, view)} />
          )
        ) : (
          <div className="markdown-panes" ref={setPanes}>
            {sourceVisible && (
              <div
                className="markdown-source"
                style={
                  markdown && mode === 'split'
                    ? {
                        flex: 'none',
                        width: sourceWidth === null ? '50%' : Math.max(120, Math.min(sourceWidth, width - 120)),
                      }
                    : undefined
                }
              >
                <EditorSurface
                  active={active}
                  dark={dark}
                  onSave={onSave}
                  onRetry={onRetry}
                  onChange={onChange}
                  onLocationRevealed={onLocationRevealed}
                  onDismissConflict={onDismissConflict}
                  onDiscardConflict={onDiscardConflict}
                />
              </div>
            )}
            {markdown && mode === 'split' && width > 0 && (
              <ResizeHandle
                axis="x"
                label={t('Markdown split')}
                value={sourceWidth ?? width / 2}
                min={120}
                max={Math.max(120, width - 120)}
                onChange={setSourceWidth}
              />
            )}
            {markdown && mode !== 'edit' && <MarkdownPreview file={active} onOpenFile={onOpenFile} report={report} />}
            {editable && scientific === 'notebook' && mode === 'preview' && (
              <NotebookPreview file={active} onOpenFile={onOpenFile} report={report} />
            )}
            {editable && scientific === 'table' && mode === 'preview' && <TablePreview file={active} />}
          </div>
        )}
      </Suspense>
    </div>
  );
}
