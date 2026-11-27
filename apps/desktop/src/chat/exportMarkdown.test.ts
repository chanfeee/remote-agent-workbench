import { expect, it } from 'vitest';
import type { HistoryPage, Session } from '../bridge/types';
import { formatSessionMarkdown } from './exportMarkdown';

const session: Session = {
  id: 'session-1',
  title: 'Scan [A]',
  cwd: '/workspace',
  created_at: 1,
  updated_at: 2,
  archived: false,
  state: 'idle',
};
type Turn = HistoryPage['turns'][number];
const item = (id: string, kind: string, text = ''): Turn['items'][number] => ({
  id,
  kind,
  text,
  client_id: null,
  phase: null,
  sent_at: null,
});
const turn = (id: string, items: Turn['items']): Turn => ({
  id,
  status: 'completed',
  timing: { started_at: null, completed_at: null, duration_ms: null },
  items,
});

it('exports chronological turns, split pages and tool details with safe code fences', () => {
  const output = item('tool-1', 'commandExecution');
  output.tool = {
    id: 'tool-1',
    kind: 'commandExecution',
    title: 'Run fit',
    status: 'completed',
    input: './fit',
    output: 'log containing ```',
    changes: [{ path: 'fit.py', diff: '+fit()' }],
  };
  const answer = item('a', 'agentMessage', 'Final **result**');
  const pages: HistoryPage[] = [
    { session, next_cursor: 'older', turns: [turn('second', [answer]), turn('first', [output])] },
    { session, next_cursor: null, turns: [turn('first', [item('u', 'userMessage', 'Run the fit')])] },
  ];
  const markdown = formatSessionMarkdown(session, pages, 'lab');
  expect(markdown).toContain('# Scan \\[A\\]');
  expect(markdown).toContain('- Server: lab');
  expect(markdown).toContain('- Workspace: /workspace');
  expect(markdown).toContain('### User\n\nRun the fit\n\n### Tool · Run fit (completed)');
  expect(markdown).toContain('````\nlog containing ```\n````');
  expect(markdown).toContain('```diff\n+fit()');
  expect(markdown).toContain('## Turn second (completed)\n\n### Assistant\n\nFinal **result**');
  expect(markdown.indexOf('Turn first')).toBeLessThan(markdown.indexOf('Turn second'));
});
