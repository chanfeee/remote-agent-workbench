import { ChevronRight, ListTree } from 'lucide-react';
import { memo, useId } from 'react';
import type { ToolItem } from '../bridge/types';
import type { FileChange } from '../files/useFiles';
import { useI18n } from '../i18n';
import { activityTitle, issueLabels, latestChanges, sameActivityCounts, type ActivitySummary } from './activitySummary';
import { toolLabel, ToolChanges, ToolMessage, ToolProgress } from './ToolMessage';
import { isWorkspaceRead } from './toolState';

type CommandGroupProps = {
  tools: ToolItem[];
  summary: ActivitySummary;
  settled: boolean;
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

function sameOperation(a?: ToolItem, b?: ToolItem) {
  return a === b || (a?.kind === b?.kind && a?.title === b?.title && a?.status === b?.status);
}

function sameGroup(previous: CommandGroupProps, next: CommandGroupProps) {
  // A collapsed group depends on its summary, actionable files and live progress.
  // Its command output only matters if the user has opened it.
  const a = previous.summary;
  const b = next.summary;
  return (
    previous.expanded === next.expanded &&
    previous.settled === next.settled &&
    previous.turn === next.turn &&
    previous.anchor === next.anchor &&
    previous.onToggle === next.onToggle &&
    previous.onDiff === next.onDiff &&
    previous.onOpenFile === next.onOpenFile &&
    previous.report === next.report &&
    previous.mcpProgress === next.mcpProgress &&
    sameActivityCounts(a.counts, b.counts) &&
    a.statuses.size === b.statuses.size &&
    [...a.statuses].every((status) => b.statuses.has(status)) &&
    sameOperation(a.running, b.running) &&
    sameOperation(a.issue, b.issue) &&
    sameItems(previous.choices, next.choices) &&
    sameItems(a.changedTools, b.changedTools) &&
    sameItems(a.runningMcpIds, b.runningMcpIds) &&
    (!next.expanded || sameItems(previous.tools, next.tools))
  );
}

export const CommandGroup = memo(function CommandGroup({
  tools,
  summary,
  settled,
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
  const { locale, t } = useI18n();
  const content = useId();
  const preview = `${content}-preview`;
  const { counts, statuses, changedTools, runningMcpIds, issue } = summary;
  const title = activityTitle(counts, locale);
  const running = settled ? undefined : summary.running;
  const hasPreview = !expanded && Boolean(issue || running);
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
    <div className="tool command-group" data-settled={settled || undefined}>
      <button
        type="button"
        className="tool-heading"
        data-message-id={JSON.stringify(['commands', turn, anchor])}
        aria-expanded={expanded}
        aria-controls={content}
        aria-describedby={hasPreview ? preview : undefined}
        onClick={() => onToggle(turn, anchor, !expanded, choices)}
      >
        <ListTree size={14} aria-hidden="true" />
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
      {hasPreview && (
        <div id={preview} className="command-group-preview">
          {issue && (
            <ActivityPreview
              status={issue.status}
              label={t(issueLabels[issue.status])}
              operation={toolLabel(issue, locale)}
            />
          )}
          {running && (
            <ActivityPreview status="inProgress" label={t('Running')} operation={toolLabel(running, locale)} />
          )}
        </div>
      )}
      {!expanded &&
        !settled &&
        mcpProgress &&
        runningMcpIds?.map((id) => {
          const text = mcpProgress.get(id);
          return text && <ToolProgress key={id} text={text} />;
        })}
      {!expanded && changedTools && <ToolChanges changes={latestChanges(changedTools)} onDiff={onDiff} pills />}
      <div id={content} className="command-group-items" hidden={!expanded}>
        {expanded &&
          tools.map((tool) => (
            <ToolMessage
              key={tool.id}
              tool={tool}
              inline={tool.kind === 'commandExecution' || tool.kind === 'webSearch' || isWorkspaceRead(tool)}
              requestArchivedOutput={requestArchivedOutput}
              mcpProgress={settled ? undefined : mcpProgress?.get(tool.id)}
              onDiff={onDiff}
              onOpenFile={onOpenFile}
              report={report}
            />
          ))}
      </div>
    </div>
  );
}, sameGroup);

function ActivityPreview({ status, label, operation }: { status: string; label: string; operation: string }) {
  return (
    <div className="command-preview" data-status={status} title={operation}>
      <span>{label}</span> <span aria-hidden="true">·</span> {operation}
    </div>
  );
}
