import type { IBuffer } from '@xterm/xterm';

export interface TerminalMatch {
  row: number;
  column: number;
  length: number;
}

export function findTerminalMatches(buffer: IBuffer, columns: number, query: string): TerminalMatch[] {
  if (!query) return [];
  const pattern = new RegExp(query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'giu');
  const matches: TerminalMatch[] = [];
  const cell = buffer.getNullCell();

  for (let row = 0; row < buffer.length; row++) {
    const line = buffer.getLine(row)!;
    const text = line.translateToString(true, 0, columns);
    const hits = [...text.matchAll(pattern)];
    if (!hits.length) continue;

    // xterm selects cells, which may hold wide glyphs or several UTF-16 code units.
    const starts: number[] = [];
    const ends: number[] = [];
    for (let column = 0; column < Math.min(columns, line.length) && starts.length < text.length; column++) {
      line.getCell(column, cell);
      const width = cell.getWidth();
      if (!width) continue;
      const chars = cell.getChars() || ' ';
      for (let offset = 0; offset < chars.length; offset++) {
        starts.push(column);
        ends.push(column + width);
      }
    }

    for (const hit of hits) {
      const column = starts[hit.index];
      matches.push({ row, column, length: ends[hit.index + hit[0].length - 1] - column });
    }
  }
  return matches;
}
