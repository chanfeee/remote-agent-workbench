import { expect, it } from 'vitest';
import { parseDelimited } from './delimited';
import { parseNotebook } from './notebook';
import { scientificPreview } from './preview';

it('reads RFC 4180 quoted fields, multiline values, and trailing empty columns', () => {
  expect(parseDelimited('\uFEFFa,b,c\r\n"1,2","line 1\r\nline 2","a""b"\r\n3,4,', ',')).toEqual([
    ['a', 'b', 'c'],
    ['1,2', 'line 1\r\nline 2', 'a"b'],
    ['3', '4', ''],
  ]);
  expect(parseDelimited('left\tright\n"a\tb"\t<svg>\n', '\t')).toEqual([
    ['left', 'right'],
    ['a\tb', '<svg>'],
  ]);
  expect(() => parseDelimited('a,"b', ',')).toThrow('quoted field');
  expect(() => parseDelimited('a,"b"x', ',')).toThrow('after a quoted field');
  expect(scientificPreview('data.TSV')).toBe('table');
});

it('projects safe notebook data and ignores interactive or HTML outputs', () => {
  const notebook = parseNotebook(
    JSON.stringify({
      cells: [
        { cell_type: 'markdown', source: ['# Results\n', '<script>ignored()</script>'] },
        {
          cell_type: 'code',
          execution_count: 3,
          source: 'print(x)',
          outputs: [
            { output_type: 'stream', text: ['stdout\n'] },
            { output_type: 'error', traceback: ['one', 'two'] },
            { output_type: 'execute_result', data: { 'text/plain': '<b>literal</b>', 'text/html': '<script />' } },
            { output_type: 'display_data', data: { 'image/png': ['aGVs', 'bG8='] } },
            { output_type: 'display_data', data: { 'image/jpeg': 'data:text/html,aGVs', 'image/svg+xml': '<svg />' } },
          ],
        },
      ],
    }),
  );
  expect(scientificPreview('analysis.IPYNB')).toBe('notebook');
  expect(notebook[0]).toMatchObject({ kind: 'markdown', source: '# Results\n<script>ignored()</script>' });
  expect(notebook[1]).toMatchObject({
    kind: 'code',
    execution: 3,
    source: 'print(x)',
    outputs: [
      { kind: 'text', text: 'stdout\n' },
      { kind: 'text', text: 'one\ntwo' },
      { kind: 'text', text: '<b>literal</b>' },
      { kind: 'image', src: 'data:image/png;base64,aGVsbG8=' },
    ],
  });
  expect(() => parseNotebook('{}')).toThrow('cells array');
});
