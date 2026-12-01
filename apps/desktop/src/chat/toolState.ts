import type { ToolItem } from '../bridge/types';

const ended = (status: string) =>
  ['completed', 'failed', 'declined', 'cancelled', 'canceled', 'interrupted'].includes(status);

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
