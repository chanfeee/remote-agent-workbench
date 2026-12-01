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

export function parseChanges(text: string): PatchHunk[] {
  return parsePatch(text).flatMap((file) =>
    file.hunks.map((hunk, index) => {
      let before = hunk.oldStart;
      let after = hunk.newStart;
      let noNewline = false;
      const unified: PatchRow[] = [];
      const split: PatchRow[] = [];
      // Each side fills its own column until the next shared context row.
      let splitBefore = 0;
      let splitAfter = 0;
      for (const line of hunk.lines) {
        switch (line[0]) {
          case '-': {
            const entry = { number: before++, text: line.slice(1) };
            unified.push({ before: entry, changed: true });
            if (splitBefore < splitAfter) split[splitBefore].before = entry;
            else split.push({ before: entry, after: undefined, changed: true });
            splitBefore++;
            break;
          }
          case '+': {
            const entry = { number: after++, text: line.slice(1) };
            unified.push({ after: entry, changed: true });
            if (splitAfter < splitBefore) split[splitAfter].after = entry;
            else split.push({ before: undefined, after: entry, changed: true });
            splitAfter++;
            break;
          }
          case ' ': {
            const text = line.slice(1);
            const row = { before: { number: before++, text }, after: { number: after++, text }, changed: false };
            unified.push(row);
            split.push(row);
            splitBefore = splitAfter = split.length;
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
      return {
        label: `@@ -${hunk.oldStart},${hunk.oldLines} +${hunk.newStart},${hunk.newLines} @@`,
        omitted,
        noNewline,
        unified,
        split,
      };
    }),
  );
}
