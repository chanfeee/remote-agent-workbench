import { expect, it } from 'vitest';
import { editorThemes } from './editorThemes';

it('defines fixed, independent palettes for the light and dark Monaco themes', () => {
  const light = editorThemes['remote-light'];
  const dark = editorThemes['remote-dark'];
  expect(light.colors).not.toBe(dark.colors);
  expect(light).toMatchObject({
    base: 'vs',
    colors: { 'editor.background': '#FFFFFF', 'editorLineNumber.foreground': '#999999' },
  });
  expect(dark).toMatchObject({
    base: 'vs-dark',
    colors: { 'editor.background': '#212121', 'editorLineNumber.foreground': '#777777' },
  });
});
