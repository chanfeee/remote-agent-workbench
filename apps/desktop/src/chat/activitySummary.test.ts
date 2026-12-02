import { expect, it } from 'vitest';
import type { ToolItem } from '../bridge/types';
import { activityTitle, addActivity, commandActivity, latestChanges, type ActivitySummary } from './activitySummary';

const step = (kind: string, fields: Partial<ToolItem> = {}): ToolItem => ({
  id: kind,
  kind,
  title: kind,
  status: 'completed',
  output: '',
  changes: [],
  ...fields,
});

it('summarizes rendered steps and reports the latest running and unsuccessful operations', () => {
  const mcp = step('mcpToolCall', { status: 'inProgress' });
  const stopped = step('subagentWait', { status: 'interrupted' });
  const tools = [
    step('commandExecution', {
      read_files: [
        { name: 'one', path: '/one' },
        { name: 'two', path: '/two' },
      ],
    }),
    step('commandExecution', { status: 'inProgress' }),
    step('fileChange'),
    step('webSearch'),
    step('mcpToolCall', { title: 'raw_agent_workspace · read_workspace_file' }),
    mcp,
    step('dynamicToolCall', { status: 'declined' }),
    step('subAgentActivity'),
    stopped,
    step('reasoning'),
  ];
  const summary: ActivitySummary = { counts: {}, statuses: new Set() };
  for (const tool of tools) {
    const category = commandActivity(tool);
    expect(category).toBeDefined();
    addActivity(summary, tool, category!);
  }

  expect(summary.running).toBe(mcp);
  expect(summary.runningMcpIds).toEqual([mcp.id]);
  expect(summary.issue).toBe(stopped);
  expect(summary.statuses).toEqual(new Set(['completed', 'inProgress', 'declined', 'interrupted']));
  expect(activityTitle(summary.counts, 'en')).toBe(
    '1 command · 3 file reads · 1 edit · 1 web action · 2 tool calls · 2 subagent steps · 1 reasoning step',
  );
  expect(activityTitle(summary.counts, 'zh-CN')).toBe(
    '1 条命令 · 读取 3 个文件 · 1 次编辑 · 1 次网页操作 · 2 次工具调用 · 2 个子代理步骤 · 1 个推理步骤',
  );
  expect(commandActivity(step('contextCompaction'))).toBeUndefined();
});

it('keeps the latest diff per path and preserves command provenance', () => {
  const older = { path: 'old.txt', diff: 'Earlier edit' };
  const newer = { path: 'old.txt', diff: 'Later edit' };
  const created = { path: 'new.txt', diff: 'Created by command' };
  const tools = [step('commandExecution', { changes: [older, created] }), step('fileChange', { changes: [newer] })];
  expect(latestChanges(tools)).toEqual([newer, { ...created, source: 'command' }]);
});
