import remarkGfm from 'remark-gfm';
import remarkMath from 'remark-math';
import remarkParse from 'remark-parse';
import { unified } from 'unified';
import { escaped } from './math';

export const markdownSyntax = [remarkGfm, remarkMath];
const parser = unified().use(remarkParse).use(markdownSyntax).freeze();

type MarkdownBlocks = {
  source: string;
  completed: readonly string[];
  tail: string;
};

export function splitMarkdownBlocks(source: string, previous?: MarkdownBlocks): MarkdownBlocks {
  const appended = previous && source.startsWith(previous.source);
  const completed = appended ? previous.completed : [];
  const offset = appended ? previous.source.length - previous.tail.length : 0;
  const tail = source.slice(offset);
  // Definitions can also resolve shortcut references in any earlier block.
  if (/\]:|\]\[|\[\^/.test(tail)) return { source, completed: [], tail: source };

  const { children } = parser.parse(tail);
  const lines = [0];
  for (const newline of tail.matchAll(/\r\n|[\r\n]/g)) lines.push(newline.index + newline[0].length);

  // The alternate TeX delimiters are interpreted by our rendering plugin and
  // can span several nodes in the unmodified Markdown tree.
  const delimiters = tail.matchAll(/\\([()[\]])/g);
  const open = new Set<string>();
  let delimiter = delimiters.next();
  let start = 0;
  const added: string[] = [];
  for (let i = 1; i < children.length; i++) {
    const line = children[i].position!.start.line;
    const cut = lines[line - 1];
    if (line < 2 || /[^ \t\r\n]/.test(tail.slice(lines[line - 2], cut))) continue;
    // A partial line can turn into another item of the preceding list.
    if (children[i - 1].type === 'list' && line === lines.length) continue;
    while (!delimiter.done && delimiter.value.index < cut) {
      const { 1: marker, index } = delimiter.value;
      if (!escaped(tail, index)) {
        if (marker === '(' || marker === '[') open.add(marker);
        else open.delete(marker === ')' ? '(' : '[');
      }
      delimiter = delimiters.next();
    }
    if (open.size) continue;
    added.push(tail.slice(start, cut));
    start = cut;
  }
  return { source, completed: added.length ? [...completed, ...added] : completed, tail: tail.slice(start) };
}
