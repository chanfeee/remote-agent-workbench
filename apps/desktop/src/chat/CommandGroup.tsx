import { ChevronRight, Terminal } from 'lucide-react';
import { memo, useId } from 'react';
import type { ToolItem } from '../bridge/types';
import type { FileChange } from '../files/useFiles';
import { useI18n } from '../i18n';
import { ToolChanges, ToolMessage, ToolProgress } from './ToolMessage';
import { isWorkspaceRead } from './toolState';

export function commandActivity(tool: ToolItem | undefined) {
  if (!tool) return;
  if (tool.kind === 'commandExecution') {
    if (tool.changes.length) return 'command';
    if (tool.read_files?.length) return 'read';
    return 'command';
  }
  if (tool.kind === 'webSearch') return 'web';
  if (isWorkspaceRead(tool)) return 'read';
}

export type CommandActivity = NonNullable<ReturnType<typeof commandActivity>>;

type CommandGroupProps = {
  tools: ToolItem[];
  changes?: ToolItem[];
  runningMcpTools?: ToolItem[];
  counts: Record<CommandActivity, number>;
  statuses: ReadonlySet<string>;
  mcpProgress?: ReadonlyMap<string, string>;
  turn: string | null;
  anchor: string;
  choices?: string[];
  expanded: boolean;
  onToggle: (turn: string | null, anchor: string, expanded: boolean, choices?: string[]) => void;
  onDiff: (change: FileChange) => void;
  onOpenFile?: (href: string) => Promise<void>;
  report: (error: unknown) => void;
};

function sameItems<T>(a?: readonly T[], b?: readonly T[]) {
  return a === b || (a?.length === b?.length && !!a?.every((item, index) => item === b?.[index]));
}

function sameGroup(previous: CommandGroupProps, next: CommandGroupProps) {
  // A collapsed group depends on its summary, actionable files and live progress.
  // Its command output only matters if the user has opened it.
  return (
    previous.expanded === next.expanded &&
    previous.turn === next.turn &&
    previous.anchor === next.anchor &&
    previous.onToggle === next.onToggle &&
    previous.onDiff === next.onDiff &&
    previous.onOpenFile === next.onOpenFile &&
    previous.report === next.report &&
    previous.mcpProgress === next.mcpProgress &&
    previous.counts.command === next.counts.command &&
    previous.counts.read === next.counts.read &&
    previous.counts.web === next.counts.web &&
    previous.statuses.size === next.statuses.size &&
    [...previous.statuses].every((status) => next.statuses.has(status)) &&
    sameItems(previous.choices, next.choices) &&
    sameItems(previous.changes, next.changes) &&
    sameItems(previous.runningMcpTools, next.runningMcpTools) &&
    (!next.expanded || sameItems(previous.tools, next.tools))
  );
}

export const CommandGroup = memo(function CommandGroup({
  tools,
  changes,
  runningMcpTools,
  counts,
  statuses,
  mcpProgress,
  turn,
  anchor,
  choices,
  expanded,
  onToggle,
  onDiff,
  onOpenFile,
  report,
}: CommandGroupProps) {
  const { t } = useI18n();
  const content = useId();
  const title = [
    counts.command && (counts.command === 1 ? t('1 command') : t('{count} commands', { count: counts.command })),
    counts.read && (counts.read === 1 ? t('1 file read') : t('{count} file reads', { count: counts.read })),
    counts.web && (counts.web === 1 ? t('1 web action') : t('{count} web actions', { count: counts.web })),
  ]
    .filter(Boolean)
    .join(' · ');
  const running = statuses.has('inProgress');
  const failed = statuses.has('failed');
  const interrupted = statuses.has('interrupted');
  const cancelled = statuses.has('cancelled') || statuses.has('canceled');
  const declined = statuses.has('declined');
  // Opening an archived group can otherwise start a native request for every tool.
  let archivedOutputs = 0;
  const requestArchivedOutput =
    expanded &&
    tools.some(({ output_source }) => {
      if (output_source) archivedOutputs++;
      return archivedOutputs > 1;
    });

  return (
    <div className="tool command-group">
      <button
        type="button"
        className="tool-heading"
        data-message-id={JSON.stringify(['commands', turn, anchor])}
        aria-expanded={expanded}
        aria-controls={content}
        onClick={() => onToggle(turn, anchor, !expanded, choices)}
      >
        <Terminal size={14} aria-hidden="true" />
        <span className="tool-title" title={title}>
          {title}
        </span>
        <span className="tool-status command-group-status">
          {running && <span data-status="inProgress">{t('Running')}</span>}
          {failed && <span data-status="failed">{t('Failed')}</span>}
          {declined && <span data-status="declined">{t('Declined')}</span>}
          {interrupted && <span>{t('Interrupted')}</span>}
          {cancelled && <span>{t('Cancelled')}</span>}
        </span>
        <ChevronRight className="tool-chevron" size={13} aria-hidden="true" />
      </button>
      <div id={content} className="command-group-items" hidden={!expanded}>
        {expanded &&
          tools.map((tool) => (
            <ToolMessage
              key={tool.id}
              tool={tool}
              inline
              requestArchivedOutput={requestArchivedOutput}
              mcpProgress={mcpProgress?.get(tool.id)}
              onDiff={onDiff}
              onOpenFile={onOpenFile}
              report={report}
            />
          ))}
      </div>
      {!expanded &&
        mcpProgress &&
        runningMcpTools?.map((tool) => {
          const text = mcpProgress.get(tool.id);
          return text && <ToolProgress key={tool.id} text={text} />;
        })}
      {changes?.map((tool) => (
        <ToolChanges key={tool.id} tool={tool} onDiff={onDiff} />
      ))}
    </div>
  );
}, sameGroup);
