import { expect, it } from 'vitest';
import { parseChanges } from './patch';

it('keeps real line numbers and aligns unequal replacements without joining separate hunks', () => {
  const hunks = parseChanges(
    '--- a/a.txt\n+++ b/a.txt\n@@ -10,3 +10,4 @@\n context\n-old\n+new\n+extra\n tail\n@@ -90 +91 @@\n-later\n+changed\n',
  );
  expect(hunks).toHaveLength(2);
  expect(hunks[0].split).toEqual([
    { before: { number: 10, text: 'context' }, after: { number: 10, text: 'context' }, changed: false },
    { before: { number: 11, text: 'old' }, after: { number: 11, text: 'new' }, changed: true },
    { before: undefined, after: { number: 12, text: 'extra' }, changed: true },
    { before: { number: 12, text: 'tail' }, after: { number: 13, text: 'tail' }, changed: false },
  ]);
  expect(hunks[1].split[0]).toMatchObject({ before: { number: 90 }, after: { number: 91 } });
  expect(hunks[0].unified).toHaveLength(5);
});
it('handles headerless additions, deletions and empty lines without counting EOF markers as content', () => {
  expect(parseChanges('@@ -0,0 +1,2 @@\n+hello\n+\n\\ No newline at end of file\n')[0].split).toEqual([
    { before: undefined, after: { number: 1, text: 'hello' }, changed: true },
    { before: undefined, after: { number: 2, text: '' }, changed: true },
  ]);
  expect(parseChanges('@@ -1 +0,0 @@\n-gone\n')[0].split[0]).toEqual({
    before: { number: 1, text: 'gone' },
    after: undefined,
    changed: true,
  });
  expect(parseChanges('')).toEqual([]);
  expect(parseChanges('unrecognized content')).toEqual([]);
});

it('aligns each changed block independently and reuses the split rows', () => {
  const [hunk] = parseChanges(
    '@@ -1,4 +1,4 @@\r\n-old\r\n+新\r\n+🙂\r\n context\r\n-first\r\n-second\r\n+終\r\n\\ No newline at end of file\r\n',
  );
  const split = hunk.split;
  expect(split.map((row) => [row.before?.number, row.before?.text, row.after?.number, row.after?.text])).toEqual([
    [1, 'old\r', 1, '新\r'],
    [undefined, undefined, 2, '🙂\r'],
    [2, 'context\r', 3, 'context\r'],
    [3, 'first\r', 4, '終\r'],
    [4, 'second\r', undefined, undefined],
  ]);
  expect(hunk.unified.map((row) => (row.after ?? row.before)?.text)).toEqual([
    'old\r',
    '新\r',
    '🙂\r',
    'context\r',
    'first\r',
    'second\r',
    '終\r',
  ]);
  expect(hunk.noNewline).toBe(true);
  expect(hunk.split).toBe(split);
});

it('pairs interleaved changes by each side’s order and keeps the unified input order', () => {
  const [hunk] = parseChanges('@@ -1,4 +1,4 @@\n+first\n-old\n-next\n+second\n+third\n same\n-last\n');
  expect(hunk.unified.map((row) => (row.after ?? row.before)?.text)).toEqual([
    'first',
    'old',
    'next',
    'second',
    'third',
    'same',
    'last',
  ]);
  expect(hunk.split.map((row) => [row.before?.text, row.after?.text])).toEqual([
    ['old', 'first'],
    ['next', 'second'],
    [undefined, 'third'],
    ['same', 'same'],
    ['last', undefined],
  ]);
});
