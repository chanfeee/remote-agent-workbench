import { Terminal } from '@xterm/xterm';
import { expect, it } from 'vitest';
import { findTerminalMatches } from './terminalMatches';

it('finds literal matches in terminal scrollback, ignoring case and using cell coordinates', async () => {
  const term = new Terminal({ cols: 24, rows: 2 });
  try {
    await new Promise<void>((done) => term.write('界A+b a+B\r\nno hit\r\na+b\r\n', done));
    expect(findTerminalMatches(term.buffer.active, term.cols, 'a+b')).toEqual([
      { row: 0, column: 2, length: 3 },
      { row: 0, column: 6, length: 3 },
      { row: 2, column: 0, length: 3 },
    ]);
    expect(findTerminalMatches(term.buffer.active, term.cols, '界a')).toEqual([{ row: 0, column: 0, length: 3 }]);
    expect(findTerminalMatches(term.buffer.active, term.cols, '')).toEqual([]);
  } finally {
    term.dispose();
  }
});
