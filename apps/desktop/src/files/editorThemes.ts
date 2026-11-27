import type { editor } from 'monaco-editor';

function theme(
  base: 'vs' | 'vs-dark',
  background: string,
  foreground: string,
  lineNumber: string,
  border: string,
  scrollbar: string,
): editor.IStandaloneThemeData {
  return {
    base,
    inherit: true,
    rules: [],
    colors: {
      'editor.background': background,
      'editor.foreground': foreground,
      'editorLineNumber.foreground': lineNumber,
      'editorWidget.background': background,
      'editorWidget.border': border,
      'editorGutter.background': background,
      'scrollbarSlider.background': scrollbar + '73',
      'scrollbarSlider.hoverBackground': scrollbar + 'a6',
      'scrollbarSlider.activeBackground': scrollbar + 'cc',
      'scrollbar.shadow': '#00000000',
    },
  };
}

export const editorThemes = {
  'remote-light': theme('vs', '#FFFFFF', '#0D0D0D', '#999999', '#E5E5E5', '#666666'),
  'remote-dark': theme('vs-dark', '#212121', '#ECECEC', '#777777', '#3B3B3B', '#a3a3a3'),
};
