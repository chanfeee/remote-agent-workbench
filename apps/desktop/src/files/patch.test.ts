import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { expect, it } from 'vitest';
import { ChangeView } from './ChangeView';
import { mapPatchRows, parseChanges } from './patch';

function splitRows(hunk: ReturnType<typeof parseChanges>[number]) {
  return mapPatchRows(hunk, true, (before, after, changed) => ({ before, after, changed }));
}

it('keeps real line numbers and aligns unequal replacements without joining separate hunks', () => {
  const hunks = parseChanges(
    '--- a/a.txt\n+++ b/a.txt\n@@ -10,3 +10,4 @@\n context\n-old\n+new\n+extra\n tail\n@@ -90 +91 @@\n-later\n+changed\n',
  );
  expect(hunks).toHaveLength(2);
  expect(splitRows(hunks[0])).toEqual([
    { before: { number: 10, text: 'context' }, after: { number: 10, text: 'context' }, changed: false },
    { before: { number: 11, text: 'old' }, after: { number: 11, text: 'new' }, changed: true },
    { before: undefined, after: { number: 12, text: 'extra' }, changed: true },
    { before: { number: 12, text: 'tail' }, after: { number: 13, text: 'tail' }, changed: false },
  ]);
  expect(splitRows(hunks[1])[0]).toMatchObject({ before: { number: 90 }, after: { number: 91 } });
  expect(hunks[0].unified).toHaveLength(5);
});
it('handles headerless additions, deletions and empty lines without counting EOF markers as content', () => {
  expect(splitRows(parseChanges('@@ -0,0 +1,2 @@\n+hello\n+\n\\ No newline at end of file\n')[0])).toEqual([
    { before: undefined, after: { number: 1, text: 'hello' }, changed: true },
    { before: undefined, after: { number: 2, text: '' }, changed: true },
  ]);
  expect(splitRows(parseChanges('@@ -1 +0,0 @@\n-gone\n')[0])[0]).toEqual({
    before: { number: 1, text: 'gone' },
    after: undefined,
    changed: true,
  });
  expect(parseChanges('')).toEqual([]);
  expect(parseChanges('unrecognized content')).toEqual([]);
});

it('aligns each changed block independently and shares line data between layouts', () => {
  const [hunk] = parseChanges(
    '@@ -1,4 +1,4 @@\r\n-old\r\n+新\r\n+🙂\r\n context\r\n-first\r\n-second\r\n+終\r\n\\ No newline at end of file\r\n',
  );
  const split = splitRows(hunk);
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
  expect(split[0].before).toBe(hunk.unified[0].before);
  expect(split[0].after).toBe(hunk.unified[1].after);
  expect(split[2].before).toBe(hunk.unified[3].before);
  expect(split[2].after).toBe(hunk.unified[3].after);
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
  expect(splitRows(hunk).map((row) => [row.before?.text, row.after?.text])).toEqual([
    ['old', 'first'],
    ['next', 'second'],
    [undefined, 'third'],
    ['same', 'same'],
    ['last', undefined],
  ]);
  expect(mapPatchRows(hunk, true, (before, after, _, index) => [index, before?.text, after?.text], 1, 4)).toEqual([
    [1, 'next', 'second'],
    [2, undefined, 'third'],
    [3, 'same', 'same'],
  ]);
});

it('mounts only the first window of a large patch', () => {
  const diff = '@@ -0,0 +1,1200 @@\n' + '+added\n'.repeat(1200);
  const html = renderToStaticMarkup(createElement(ChangeView, { diff, source: 'git' }));
  expect(html).toContain('data-after="1"');
  expect(html).not.toContain('data-after="1200"');
  expect(html.match(/class="change-row"/g)?.length).toBeLessThan(100);
});
