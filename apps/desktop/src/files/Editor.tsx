import { ErrorText } from '../i18n/controls';
import { useI18n } from '../i18n';
import { lazy, Suspense, useState } from 'react';
import type { MarkdownMode, PreviewView, EditorView } from '../bridge/editor';
import { call, failure } from '../bridge/client';
import { previewType } from './preview';
import type { FileContext } from '../bridge/files';
import { Empty } from '../ui/controls';
import { EditorHeader } from './EditorHeader';
import { EditorSkeleton } from './FileLoading';
import { visibleIn } from './context';
import { currentFilePath, type FileTab } from './tabs';
import type { FileChange, useFiles } from './useFiles';
import { ChangeView } from './ChangeView';
const FileSurface = lazy(() => import('./FileSurface'));
type OpenFileTarget = ReturnType<typeof useFiles>['openTarget'];

export default function EditorPane({
  context,
  tabs,
  selected,
  dark,
  diff,
  onSelect,
  onClose,
  onSave,
  onRefresh,
  onChange,
  onHide,
  onRetry,
  onCloseDiff,
  onDismissConflict,
  onDiscardConflict,
  onWindow,
  onMode,
  onPreviewView,
  onOpenFile,
}: {
  context: FileContext | null;
  tabs: FileTab[];
  selected?: string;
  dark: boolean;
  diff: FileChange | null;
  onSelect: (key: string) => void;
  onClose: (key: string) => void;
  onSave: (key: string, resolve?: boolean) => void;
  onRefresh?: () => void;
  onChange: (key: string, text: string) => void;
  onHide: () => void;
  onRetry: (key: string) => void;
  onCloseDiff: () => void;
  onDismissConflict: (key: string) => void;
  onDiscardConflict: (key: string) => void;
  onWindow?: (key: string) => void;
  onMode: (key: string, mode: MarkdownMode, view?: EditorView) => void;
  onPreviewView: (key: string, view: PreviewView) => void;
  onOpenFile: OpenFileTarget;
}) {
  const { t } = useI18n();
  const [downloadError, setDownloadError] = useState<{ key: string; message: string } | null>(null);
  const visible = tabs.filter((buffer) => visibleIn(context, buffer));
  const active = visible.find((buffer) => buffer.key === selected) ?? visible.at(-1);
  return (
    <section className="editor-pane" aria-label={t('File editor')}>
      <EditorHeader
        tabs={visible}
        active={active}
        diff={diff}
        onSelect={onSelect}
        onClose={onClose}
        onSave={onSave}
        onRefresh={onRefresh}
        onHide={onHide}
        onCloseDiff={onCloseDiff}
        onWindow={onWindow}
      />
      {!diff && active && (
        <div className="editor-file-path" dir="ltr">
          {currentFilePath(active)}
        </div>
      )}
      {diff ? (
        <ChangeView diff={diff.diff} source={diff.source ?? 'agent'} />
      ) : active?.status === 'loading' ? (
        <EditorSkeleton />
      ) : active?.status === 'failed' ? (
        <Empty title={t('Could not open file')}>
          <ErrorText message={active.locationError ?? active.error} />
          <ErrorText message={downloadError?.key === active.key ? downloadError.message : undefined} />
          <div className="actions">
            {previewType(active.path) && (
              <button
                onClick={() => {
                  void call('transfer_download', { context: active.context, source: active.path })
                    .then((task) => task && call('transfer_run', { id: task.id }))
                    .catch((error) => setDownloadError({ key: active.key, message: failure(error).message }));
                }}
              >
                {t('Download')}
              </button>
            )}
            <button onClick={() => onClose(active.key)}>{t('Close file')}</button>
            <button onClick={() => onRetry(active.key)}>{t('Retry')}</button>
          </div>
        </Empty>
      ) : active?.status === 'ready' && context ? (
        <Suspense fallback={<EditorSkeleton />}>
          <FileSurface
            key={active.key}
            onMode={onMode}
            onPreviewView={onPreviewView}
            onOpenFile={(target) => onOpenFile(context, active.context, target)}
            active={active}
            onRetry={onRetry}
            dark={dark}
            onSave={onSave}
            onChange={onChange}
            onDismissConflict={onDismissConflict}
            onDiscardConflict={onDiscardConflict}
          />
        </Suspense>
      ) : null}
    </section>
  );
}
