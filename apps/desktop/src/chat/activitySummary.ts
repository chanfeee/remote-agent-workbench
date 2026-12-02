import type { ToolItem } from '../bridge/types';
import type { FileChange } from '../files/useFiles';
import { translate, type Locale, type Message } from '../i18n';
import { isRunningMcpTool, isWorkspaceRead } from './toolState';

const countLabels = {
  command: ['1 command', '{count} commands'],
  read: ['1 file read', '{count} file reads'],
  edit: ['1 edit', '{count} edits'],
  web: ['1 web action', '{count} web actions'],
  tool: ['1 tool call', '{count} tool calls'],
  subagent: ['1 subagent step', '{count} subagent steps'],
  reasoning: ['1 reasoning step', '{count} reasoning steps'],
} as const satisfies Record<string, readonly [Message, Message]>;

export type CommandActivity = keyof typeof countLabels;

export function commandActivity(tool: ToolItem | undefined): CommandActivity | undefined {
  if (!tool) return;
  switch (tool.kind) {
    case 'commandExecution':
      return !tool.changes.length && tool.read_files?.length ? 'read' : 'command';
    case 'webSearch':
      return 'web';
    case 'fileChange':
      return 'edit';
    case 'mcpToolCall':
      return isWorkspaceRead(tool) ? 'read' : 'tool';
    case 'dynamicToolCall':
      return 'tool';
    case 'collabAgentToolCall':
    case 'subAgentActivity':
    case 'subagentWait':
      return 'subagent';
    case 'reasoning':
      return 'reasoning';
  }
}

const categories = Object.keys(countLabels) as CommandActivity[];
export const issueLabels = {
  failed: 'Failed',
  declined: 'Declined',
  interrupted: 'Interrupted',
  cancelled: 'Cancelled',
  canceled: 'Cancelled',
} as const satisfies Record<string, Message>;
type IssueStatus = keyof typeof issueLabels;

export type ActivitySummary = {
  counts: Partial<Record<CommandActivity, number>>;
  statuses: Set<string>;
  changedTools?: ToolItem[];
  runningMcpIds?: string[];
  running?: ToolItem;
  issue?: ToolItem & { status: IssueStatus };
};

export function addActivity(summary: ActivitySummary, tool: ToolItem, category: CommandActivity) {
  const count = category === 'read' ? tool.read_files?.length || 1 : 1;
  summary.counts[category] = (summary.counts[category] ?? 0) + count;
  summary.statuses.add(tool.status);
  if (tool.changes.length) (summary.changedTools ??= []).push(tool);
  if (isRunningMcpTool(tool)) (summary.runningMcpIds ??= []).push(tool.id);
  if (tool.status === 'inProgress') summary.running = tool;
  if (isIssue(tool)) summary.issue = tool;
}

function isIssue(tool: ToolItem): tool is ToolItem & { status: IssueStatus } {
  return Object.hasOwn(issueLabels, tool.status);
}

export function activityTitle(counts: ActivitySummary['counts'], locale: Locale) {
  return categories
    .flatMap((category) => {
      const count = counts[category];
      return count ? [translate(locale, countLabels[category][count === 1 ? 0 : 1], { count })] : [];
    })
    .join(' · ');
}

export function sameActivityCounts(previous: ActivitySummary['counts'], next: ActivitySummary['counts']) {
  return categories.every((category) => previous[category] === next[category]);
}

export function toolChanges(tool: ToolItem): FileChange[] {
  return tool.kind === 'commandExecution'
    ? tool.changes.map((change) => ({ ...change, source: 'command' }))
    : tool.changes;
}

export function latestChanges(tools: readonly ToolItem[]) {
  const changes = new Map<string, FileChange>();
  for (const tool of tools) {
    for (const change of toolChanges(tool)) changes.set(change.path, change);
  }
  return [...changes.values()];
}
