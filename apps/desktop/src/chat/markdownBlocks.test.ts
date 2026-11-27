import { expect, it } from 'vitest';
import { splitMarkdownBlocks } from './markdownBlocks';

it.each([
  ['```ts\na\n\nb', '\n```'],
  ['~~~~text\na\n\n~~~\n\nb', '\n~~~~'],
  ['$$\na\n\nb', '\n$$'],
  ['\\[\na\n\nb', '\n\\]'],
  ['<script>\na\n\nb', '\n</script>'],
])('keeps a block beginning %s intact until it closes', (open, close) => {
  const intro = 'Introduction\n\n';
  const previous = splitMarkdownBlocks(intro + open);
  expect(previous.completed).toEqual([intro]);
  expect(previous.tail).toBe(open);

  const block = open + close + '\n\n';
  const next = splitMarkdownBlocks(intro + block + 'Next paragraph', previous);
  expect(next.completed).toEqual([intro, block]);
  expect(next.tail).toBe('Next paragraph');
});

it('keeps a growing GFM table together', () => {
  const intro = 'Introduction\r\n\r\n';
  const header = '| A | B |\r\n| --- | --- |\r\n';
  const previous = splitMarkdownBlocks(intro + header);
  expect(previous.completed).toEqual([intro]);
  expect(previous.tail).toBe(header);
  const table = header + '| 1 | 2 |\r\n\r\n';
  const next = splitMarkdownBlocks(intro + table + 'After the table', previous);
  expect(next.completed).toEqual([intro, table]);
  expect(next.tail).toBe('After the table');
});

it.each(['[label][target]', '[label][]', 'A footnote[^note]', '[target]:\n  /file\n  "Title"'])(
  'keeps document-wide references and definitions together: %s',
  (reference) => {
    const text = 'Introduction\n\n' + reference + '\n\nAnother paragraph';
    expect(splitMarkdownBlocks(text)).toEqual({ source: text, completed: [], tail: text });
  },
);

it('reuses its completed prefix across appends and rebuilds after a replacement', () => {
  const first = splitMarkdownBlocks('First\n\nSec');
  const next = splitMarkdownBlocks('First\n\nSecond', first);
  expect(next.completed).toBe(first.completed);
  expect(next.tail).toBe('Second');
  const replaced = splitMarkdownBlocks('Changed\n\nSecond', next);
  expect(replaced.completed).toEqual(['Changed\n\n']);
  const definition = splitMarkdownBlocks('Changed\n\nSecond\n\n[Changed]: /file', replaced);
  expect(definition.completed).toEqual([]);
  expect(definition.tail).toBe(definition.source);
});

it('keeps the list open while the next line can still become a list item', () => {
  const partial = splitMarkdownBlocks('1. First\n\n2');
  expect(partial.completed).toEqual([]);
  const continued = splitMarkdownBlocks('1. First\n\n2. Second\n\nAfter\n', partial);
  expect(continued.completed).toEqual(['1. First\n\n2. Second\n\n']);
});
