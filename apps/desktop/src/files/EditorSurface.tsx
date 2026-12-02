import { ErrorText } from '../i18n/controls';
import { displayText, useI18n } from '../i18n';
import Editor, { loader } from '@monaco-editor/react';
import * as monaco from 'monaco-editor/editor/editor.api.js';
import EditorWorker from 'monaco-editor/editor/editor.worker?worker';
import JsonWorker from 'monaco-editor/languages/features/json/json.worker?worker';
import 'monaco-editor/editor/browser/coreCommands.js';
import 'monaco-editor/editor/browser/widget/diffEditor/diffEditor.contribution.js';
import 'monaco-editor/editor/contrib/bracketMatching/browser/bracketMatching.js';
import 'monaco-editor/editor/contrib/clipboard/browser/clipboard.js';
import 'monaco-editor/editor/contrib/comment/browser/comment.js';
import 'monaco-editor/editor/contrib/contextmenu/browser/contextmenu.js';
import 'monaco-editor/editor/contrib/folding/browser/folding.js';
import 'monaco-editor/editor/contrib/hover/browser/hoverContribution.js';
import 'monaco-editor/editor/contrib/linesOperations/browser/linesOperations.js';
import 'monaco-editor/editor/contrib/multicursor/browser/multicursor.js';
import 'monaco-editor/features/codicon/register.js';
import 'monaco-editor/features/find/register.js';
import 'monaco-editor/languages/definitions/cpp/register.js';
import 'monaco-editor/languages/definitions/css/register.js';
import 'monaco-editor/languages/definitions/dockerfile/register.js';
import 'monaco-editor/languages/definitions/html/register.js';
import 'monaco-editor/languages/definitions/ini/register.js';
import 'monaco-editor/languages/definitions/javascript/register.js';
import 'monaco-editor/languages/definitions/markdown/register.js';
import 'monaco-editor/languages/definitions/python/register.js';
import 'monaco-editor/languages/definitions/r/register.js';
import 'monaco-editor/languages/definitions/rust/register.js';
import 'monaco-editor/languages/definitions/shell/register.js';
import 'monaco-editor/languages/definitions/sql/register.js';
import 'monaco-editor/languages/definitions/typescript/register.js';
import 'monaco-editor/languages/definitions/xml/register.js';
import 'monaco-editor/languages/definitions/yaml/register.js';
import 'monaco-editor/languages/features/json/register.js';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { registerEditor, revealEditorLocation } from './editorView';
import { useTransferLock } from '../transfers/store';
import { Modal } from '../ui/controls';
import { EditorSkeleton } from './FileLoading';
import { fileUri } from './context';
import type { Buffer } from './tabs';
import { editorThemes } from './editorThemes';

self.MonacoEnvironment = { getWorker: (_id, label) => (label === 'json' ? new JsonWorker() : new EditorWorker()) };
loader.config({ monaco });
for (const [name, theme] of Object.entries(editorThemes)) monaco.editor.defineTheme(name, theme);

// Monaco's INI grammar also provides basic highlighting for TOML files.
monaco.languages.register({ id: 'ini', extensions: ['.toml'] });
const options: monaco.editor.IStandaloneEditorConstructionOptions = {
  minimap: { enabled: false },
  fontSize: 13,
  fontFamily: 'SFMono-Regular, Menlo, "Cascadia Mono", Consolas, monospace',
  scrollBeyondLastLine: false,
  automaticLayout: true,
  padding: { top: 12 },
  lineNumbersMinChars: 3,
  renderLineHighlight: 'none',
  overviewRulerLanes: 0,
  fixedOverflowWidgets: true,
  scrollbar: { verticalScrollbarSize: 7, horizontalScrollbarSize: 7, useShadows: false },
};

function ConflictDiff({ original, modified, theme }: { original: string; modified: string; theme: string }) {
  const container = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const editor = monaco.editor.createDiffEditor(container.current!, {
      ...options,
      readOnly: true,
      renderSideBySide: true,
      renderOverviewRuler: false,
    });
    const models = {
      original: monaco.editor.createModel(original),
      modified: monaco.editor.createModel(modified),
    };
    const view = editor.createViewModel(models);
    editor.setModel(view);
    return () => {
      editor.dispose();
      // Cancel the worker's diff before removing the text models it reads.
      view.dispose();
      models.original.dispose();
      models.modified.dispose();
    };
  }, [original, modified]);
  useLayoutEffect(() => monaco.editor.setTheme(theme), [theme]);
  return <div ref={container} style={{ width: '100%', height: '100%' }} />;
}

export default function EditorSurface({
  active,
  dark,
  onSave,
  onRetry,
  onChange,
  onLocationRevealed,
  onDismissConflict,
  onDiscardConflict,
}: {
  active: Buffer;
  onRetry: (key: string) => void;
  dark: boolean;
  onSave: (key: string, resolve?: boolean) => void;
  onChange: (key: string, text: string) => void;
  onLocationRevealed?: (key: string) => void;
  onDismissConflict: (key: string) => void;
  onDiscardConflict: (key: string) => void;
}) {
  const { locale, t } = useI18n();
  const [editor, setEditor] = useState<monaco.editor.IStandaloneCodeEditor | null>(null);
  useEffect(() => (editor ? registerEditor(active.key, editor, active.view) : undefined), [editor, active.key]);
  useEffect(() => {
    if (!editor || !active.location) return;
    revealEditorLocation(editor, active.location);
    onLocationRevealed?.(active.key);
  }, [editor, active.key, active.location, onLocationRevealed]);
  const uploading = useTransferLock(active.server, active.root, active.path);
  const theme = dark ? 'remote-dark' : 'remote-light';
  return (
    <>
      {active.pendingMove && (
        <div className="editor-status">
          <ErrorText message={active.locationError} />
          <button onClick={() => onRetry(active.key)}>{t('Retry move')}</button>
        </div>
      )}
      <div className="monaco-surface">
        <Editor
          loading={<EditorSkeleton />}
          theme={theme}
          path={fileUri(active)}
          defaultLanguage={/\.ipynb$/i.test(active.path) ? 'json' : undefined}
          value={active.text}
          options={{ ...options, ariaLabel: t('Editor content'), readOnly: uploading || !!active.transferring }}
          wrapperProps={{ style: { display: 'flex', position: 'absolute', inset: 0 } }}
          onMount={setEditor}
          onChange={(value) => onChange(active.key, value ?? '')}
        />
      </div>
      <div className="editor-status">
        <span>UTF-8</span>
        <span>
          {active.transferring ? (
            t('Opening in new window…')
          ) : active.pendingMove ? (
            t('Move conflict · Changes kept')
          ) : !active.context ? (
            active.locationError ? (
              <button title={displayText(locale, active.locationError)} onClick={() => onRetry(active.key)}>
                {t('Reconnect file')}
              </button>
            ) : (
              t('Connecting file…')
            )
          ) : uploading ? (
            t('Upload in progress · Read only')
          ) : active.saving ? (
            t('Saving…')
          ) : active.text === active.original ? (
            t('Saved')
          ) : (
            t('Unsaved changes')
          )}
        </span>
      </div>
      {active.conflict && (
        <ConflictModal
          active={active}
          remote={active.conflict.text}
          dark={dark}
          onClose={() => onDismissConflict(active.key)}
          onDiscard={() => onDiscardConflict(active.key)}
          onSave={() => onSave(active.key, true)}
        />
      )}
    </>
  );
}

export function ConflictModal({
  active,
  remote,
  dark,
  onClose,
  onDiscard,
  onSave,
}: {
  active: Buffer;
  remote: string;
  dark: boolean;
  onClose: () => void;
  onDiscard: () => void;
  onSave: () => void;
}) {
  const { t } = useI18n();
  return (
    <Modal
      closeLabel={t('Close')}
      title={t('This file changed remotely')}
      description={t('Compare the remote version with your edits before saving.')}
      onClose={onClose}
      wide
    >
      <div className="conflict-labels">
        <span>{t('Remote version')}</span>
        <span>{t('Your edits')}</span>
      </div>
      <div className="conflict-editor">
        <ConflictDiff
          key={active.key}
          original={remote}
          modified={active.text}
          theme={dark ? 'remote-dark' : 'remote-light'}
        />
      </div>
      <div className="actions">
        <button disabled={active.saving || !!active.pendingMove} onClick={onDiscard}>
          {t('Discard my edits')}
        </button>
        <button className="primary" disabled={active.saving || !!active.pendingMove} onClick={onSave}>
          {t('Save my version')}
        </button>
      </div>
    </Modal>
  );
}
