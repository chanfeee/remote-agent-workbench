import type { editor } from 'monaco-editor';
import type { EditorLocation, EditorView } from '../bridge/editor';
const editors = new Map<string, editor.IStandaloneCodeEditor>();
export function captureView(key: string): EditorView | undefined {
  const editor = editors.get(key);
  const position = editor?.getPosition();
  return editor && position
    ? { line: position.lineNumber, column: position.column, top: editor.getScrollTop(), left: editor.getScrollLeft() }
    : undefined;
}
export function registerEditor(key: string, editor: editor.IStandaloneCodeEditor, view?: EditorView) {
  editors.set(key, editor);
  if (view) {
    editor.setPosition({ lineNumber: view.line, column: view.column });
    editor.setScrollPosition({ scrollTop: view.top, scrollLeft: view.left });
  }
  return () => {
    if (editors.get(key) === editor) editors.delete(key);
  };
}

export function revealEditorLocation(editor: editor.IStandaloneCodeEditor, location: EditorLocation) {
  const model = editor.getModel();
  if (!model) return;
  const lineNumber = Math.min(location.line, model.getLineCount());
  let column = 1;
  let point = 1;
  // Search columns count Unicode code points and Monaco columns count UTF-16 code units.
  for (const character of model.getLineContent(lineNumber)) {
    if (point++ === location.column) break;
    column += character.length;
  }
  const position = { lineNumber, column };
  editor.setPosition(position);
  editor.revealPositionInCenter(position);
  editor.focus();
}

export function selectedEditorText(key: string) {
  const editor = editors.get(key);
  const selection = editor?.getSelection();
  const model = editor?.getModel();
  if (!selection || !model) return undefined;
  const { startLineNumber, startColumn, endLineNumber, endColumn } = selection;
  const offset = model.getOffsetAt(selection.getStartPosition());
  const end = model.getOffsetAt(selection.getEndPosition());
  const limit = 8000;
  const truncated = end - offset > limit;
  const range = truncated
    ? {
        startLineNumber,
        startColumn,
        endLineNumber: model.getPositionAt(offset + limit).lineNumber,
        endColumn: model.getPositionAt(offset + limit).column,
      }
    : selection;
  return { startLineNumber, startColumn, endLineNumber, endColumn, text: model.getValueInRange(range), truncated };
}
