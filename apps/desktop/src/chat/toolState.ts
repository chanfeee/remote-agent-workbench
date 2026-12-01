import type { ToolItem } from '../bridge/types';

const MAX_MCP_PROGRESS_ITEMS = 64;

export function isWorkspaceRead(tool: ToolItem) {
  return tool.kind === 'mcpToolCall' && tool.title === 'raw_agent_workspace · read_workspace_file';
}

const ended = (status: string) =>
  ['completed', 'failed', 'declined', 'cancelled', 'canceled', 'interrupted'].includes(status);

export function isRunningMcpTool(tool: ToolItem | undefined) {
  return tool?.kind === 'mcpToolCall' && tool.status === 'inProgress';
}

export function updateMcpProgress(current: ReadonlyMap<string, string>, item: string, text: string) {
  if ((current.get(item) ?? '') === text) return current;
  const updated = new Map(current);
  updated.delete(item);
  if (text) {
    updated.set(item, text);
    if (updated.size > MAX_MCP_PROGRESS_ITEMS) {
      const oldest = updated.keys().next().value;
      if (oldest !== undefined) updated.delete(oldest);
    }
  }
  return updated;
}

// A history response may predate live output; a final aggregate is authoritative.
export function mergeTool(previous: ToolItem | undefined, incoming: ToolItem): ToolItem {
  if (!previous) return incoming;
  const current = ended(previous.status) && !ended(incoming.status) ? previous : incoming;
  const other = current === incoming ? previous : incoming;
  const output = ended(current.status)
    ? current.output || other.output
    : incoming.output.length >= previous.output.length
      ? incoming.output
      : previous.output;
  const outputSource = current.output_source ?? (!output ? other.output_source : undefined);
  return {
    ...other,
    ...current,
    status: current.status || other.status,
    // The expanded view reads persisted output through the source.
    output: outputSource ? '' : output,
    output_source: outputSource,
    input: current.input ?? other.input,
    // A newer command record can supersede a previously reported read.
    read_files: current.read_files,
    links: current.links?.length ? current.links : other.links,
    changes: current.changes.length ? current.changes : other.changes,
  };
}
