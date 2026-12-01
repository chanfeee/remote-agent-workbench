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
interface PatchHunk {
  label: string;
  omitted: boolean;
  noNewline: boolean;
  unified: PatchRow[];
  split: PatchRow[];
}

function alignRows(unified: PatchRow[]): PatchRow[] {
  const split: PatchRow[] = [];
  let before = 0;
  let after = 0;
  for (const row of unified) {
    if (!row.changed) {
      split.push(row);
      before = after = split.length;
      continue;
    }
    // Each side fills its own column until the next shared context line.
    const index = row.before ? before++ : after++;
    const pair = (split[index] ??= { before: undefined, after: undefined, changed: true });
    if (row.before) pair.before = row.before;
    else pair.after = row.after;
  }
  return split;
}

export function parseChanges(text: string): PatchHunk[] {
  return parsePatch(text).flatMap((file) =>
    file.hunks.map((hunk, index) => {
      let before = hunk.oldStart;
      let after = hunk.newStart;
      let noNewline = false;
      const unified: PatchRow[] = [];
      for (const line of hunk.lines) {
        switch (line[0]) {
          case '-':
            unified.push({ before: { number: before++, text: line.slice(1) }, changed: true });
            break;
          case '+':
            unified.push({ after: { number: after++, text: line.slice(1) }, changed: true });
            break;
          case ' ': {
            const text = line.slice(1);
            unified.push({ before: { number: before++, text }, after: { number: after++, text }, changed: false });
            break;
          }
          case '\\':
            noNewline ||= line.startsWith('\\ No newline');
            break;
          default:
            throw new Error('Unsupported patch line');
        }
      }
      const previous = file.hunks[index - 1];
      const omitted =
        hunk.oldStart > (previous ? previous.oldStart + previous.oldLines : 1) ||
        hunk.newStart > (previous ? previous.newStart + previous.newLines : 1);
      let split: PatchRow[] | undefined;
      return {
        label: `@@ -${hunk.oldStart},${hunk.oldLines} +${hunk.newStart},${hunk.newLines} @@`,
        omitted,
        noNewline,
        unified,
        // The viewer starts in unified mode and may never need the split rows.
        get split() {
          return (split ??= alignRows(unified));
        },
      };
    }),
  );
}
