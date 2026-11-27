import { call } from '../bridge/client';
import type { Commands } from '../bridge/commands';
import type { HistoryPage, Session, ToolItem } from '../bridge/types';

type Turn = HistoryPage['turns'][number];
const normalized = (value: string) => value.replace(/\s+/g, ' ').trim();
const inline = (value: string) => normalized(value).replace(/[\\`*_{}\[\]<>#|&]/g, '\\$&');

function code(text: string, syntax = '') {
  let width = 3;
  for (const match of text.matchAll(/`+/g)) width = Math.max(width, match[0].length + 1);
  const fence = '`'.repeat(width);
  return `${fence}${syntax}\n${text}${text.endsWith('\n') ? '' : '\n'}${fence}`;
}

function toolMarkdown(tool: ToolItem) {
  const heading = `### Tool · ${inline(tool.title || tool.kind)} (${inline(tool.status)})`;
  const changes = tool.changes.map(({ path, diff }) =>
    [`**${inline(path)}**`, diff && code(diff, 'diff')].filter(Boolean).join('\n\n'),
  );
  const links = tool.links?.map((link) => `- ${inline(link.title || link.url)} — ${inline(link.url)}`) ?? [];
  return [
    heading,
    tool.input && code(tool.input),
    tool.output && code(tool.output),
    ...changes,
    links.join('\n'),
  ].filter((section): section is string => Boolean(section));
}

export function formatSessionMarkdown(session: Session, pages: readonly HistoryPage[], server?: string): string {
  const turns = new Map<string, Turn>();
  // History pages arrive newest first. Turns within each page do too, but
  // the items within each turn are already chronological.
  for (const page of [...pages].reverse()) {
    for (const turn of [...page.turns].reverse()) {
      const previous = turns.get(turn.id);
      turns.set(turn.id, { ...turn, items: [...(previous?.items ?? []), ...turn.items] });
    }
  }
  const sections = [
    `# ${inline(session.title) || 'Conversation'}`,
    [
      `- Session ID: ${inline(session.id)}`,
      ...(server ? [`- Server: ${inline(server)}`] : []),
      `- Workspace: ${inline(session.cwd)}`,
      ...(session.created_at > 0 ? [`- Created: ${new Date(session.created_at * 1000).toISOString()}`] : []),
      ...(session.updated_at > 0 ? [`- Updated: ${new Date(session.updated_at * 1000).toISOString()}`] : []),
    ].join('\n'),
  ];
  for (const turn of turns.values()) {
    sections.push(`## Turn ${inline(turn.id)} (${inline(turn.status)})`);
    const seen = new Set<string>();
    for (const item of turn.items) {
      if (seen.has(item.id)) continue;
      seen.add(item.id);
      if (item.tool) sections.push(...toolMarkdown(item.tool));
      if (item.text.trim()) {
        const role = item.kind === 'userMessage' ? 'User' : item.kind === 'plan' ? 'Plan' : 'Assistant';
        sections.push(`### ${role}`, item.text);
      }
      for (const question of item.questions ?? []) {
        sections.push(
          `### Question\n\n${question.title}`,
          question.options.map((option) => `- ${inline(option)}`).join('\n'),
        );
      }
    }
  }
  return sections.join('\n\n') + '\n';
}

export async function downloadSessionMarkdown(id: string, server?: string) {
  const pages: HistoryPage[] = [];
  const cursors = new Set<string>();
  let cursor: string | null = null;
  do {
    const page: HistoryPage = await call('session_history', { id, cursor });
    pages.push(page);
    cursor = page.next_cursor;
    if (cursor !== null) {
      if (cursors.has(cursor)) throw new Error('Session history did not advance while exporting.');
      cursors.add(cursor);
    }
  } while (cursor !== null);
  for (const page of pages) {
    for (const turn of page.turns) {
      for (const { tool } of turn.items) {
        const source = tool?.output_source;
        if (!tool || !source) continue;
        const output: string[] = [];
        let offset: number | null = 0;
        do {
          const chunk: Commands['session_tool_output']['result'] = await call('session_tool_output', {
            id,
            source,
            offset,
          });
          output.push(chunk.text);
          if (chunk.next_offset !== null && chunk.next_offset <= offset)
            throw new Error('Tool output did not advance while exporting.');
          offset = chunk.next_offset;
        } while (offset !== null);
        tool.output = output.join('');
      }
    }
  }
  const session = pages[0].session;
  const markdown = formatSessionMarkdown(session, pages, server);
  const url = URL.createObjectURL(new Blob([markdown], { type: 'text/markdown;charset=utf-8' }));
  const anchor = document.createElement('a');
  anchor.href = url;
  const filename = (session.title || session.id).replace(/[^\p{L}\p{N} ._-]/gu, '_').replace(/^[ .]+|[ .]+$/g, '');
  anchor.download = `${filename.slice(0, 100) || 'conversation'}.md`;
  anchor.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
