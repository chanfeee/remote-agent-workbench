import { parsePatch } from 'diff';

interface PatchLine {
  number: number;
  text: string;
}
interface PatchRow {
  before?: PatchLine;
  after?: PatchLine;
  changed: boolean;
}
interface PatchChangeBlock {
  start: number;
  beforeCount: number;
  afterCount: number;
  interleaved: boolean;
}
export interface PatchHunk {
  label: string;
  omitted: boolean;
  noNewline: boolean;
  unified: PatchRow[];
  // Context rows are shared; a contiguous run of changes only needs its bounds in unified.
  splitBlocks: (PatchRow | PatchChangeBlock)[];
  splitRowCount: number;
}

export function mapPatchRows<T>(
  hunk: PatchHunk,
  split: boolean,
  render: (before: PatchLine | undefined, after: PatchLine | undefined, changed: boolean, index: number) => T,
  first = 0,
  last = split ? hunk.splitRowCount : hunk.unified.length,
): T[] {
  return Array.from(patchRows(hunk, split, first, last), (row, index) =>
    render(row.before, row.after, row.changed, first + index),
  );
}

export function* patchRows(
  hunk: PatchHunk,
  split: boolean,
  first = 0,
  last = split ? hunk.splitRowCount : hunk.unified.length,
): Generator<PatchRow, void> {
  if (first >= last) return;
  const { unified, splitBlocks } = hunk;
  if (!split) {
    for (let index = first; index < last; index++) yield unified[index];
    return;
  }
  let rowIndex = 0;
  for (const block of splitBlocks) {
    if (rowIndex >= last) break;
    if ('changed' in block) {
      if (rowIndex >= first) yield block;
      rowIndex++;
      continue;
    }
    const { start, beforeCount, afterCount, interleaved } = block;
    const count = Math.max(beforeCount, afterCount);
    const firstInBlock = Math.max(0, first - rowIndex);
    const lastInBlock = Math.min(count, last - rowIndex);
    rowIndex += count;
    if (firstInBlock >= lastInBlock) continue;
    let before = start + (interleaved ? 0 : firstInBlock);
    // A standard patch lists deletions before additions within a block.
    let after = interleaved ? start : start + beforeCount + firstInBlock;
    for (let index = interleaved ? 0 : firstInBlock; index < lastInBlock; index++) {
      if (interleaved) {
        // Nonstandard patches can mix additions and deletions within the same block.
        if (index < beforeCount) while (!unified[before].before) before++;
        if (index < afterCount) while (!unified[after].after) after++;
      }
      const oldLine = index < beforeCount ? unified[before++].before : undefined;
      const newLine = index < afterCount ? unified[after++].after : undefined;
      if (index >= firstInBlock) yield { before: oldLine, after: newLine, changed: true };
    }
  }
}

export function parseChanges(text: string): PatchHunk[] {
  return parsePatch(text).flatMap((file) =>
    file.hunks.map((hunk, index) => {
      let before = hunk.oldStart;
      let after = hunk.newStart;
      let noNewline = false;
      const unified: PatchRow[] = [];
      const splitBlocks: PatchHunk['splitBlocks'] = [];
      let splitRowCount = 0;
      let change: PatchChangeBlock | undefined;
      for (const line of hunk.lines) {
        switch (line[0]) {
          case '-': {
            if (!change) {
              change = { start: unified.length, beforeCount: 0, afterCount: 0, interleaved: false };
              splitBlocks.push(change);
            }
            change.beforeCount++;
            change.interleaved ||= change.afterCount > 0;
            unified.push({ before: { number: before++, text: line.slice(1) }, changed: true });
            break;
          }
          case '+': {
            if (!change) {
              change = { start: unified.length, beforeCount: 0, afterCount: 0, interleaved: false };
              splitBlocks.push(change);
            }
            change.afterCount++;
            unified.push({ after: { number: after++, text: line.slice(1) }, changed: true });
            break;
          }
          case ' ': {
            const text = line.slice(1);
            const row = { before: { number: before++, text }, after: { number: after++, text }, changed: false };
            unified.push(row);
            splitBlocks.push(row);
            splitRowCount += 1 + (change ? Math.max(change.beforeCount, change.afterCount) : 0);
            change = undefined;
            break;
          }
          case '\\':
            noNewline ||= line.startsWith('\\ No newline');
            break;
          default:
            throw new Error('Unsupported patch line');
        }
      }
      if (change) splitRowCount += Math.max(change.beforeCount, change.afterCount);
      const previous = file.hunks[index - 1];
      const omitted =
        hunk.oldStart > (previous ? previous.oldStart + previous.oldLines : 1) ||
        hunk.newStart > (previous ? previous.newStart + previous.newLines : 1);
      return {
        label: `@@ -${hunk.oldStart},${hunk.oldLines} +${hunk.newStart},${hunk.newLines} @@`,
        omitted,
        noNewline,
        unified,
        splitBlocks,
        splitRowCount,
      };
    }),
  );
}
