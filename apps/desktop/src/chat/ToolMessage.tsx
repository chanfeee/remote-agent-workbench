import { translate, useI18n, type Locale, type Message } from '../i18n';
import { Bot, Brain, ChevronRight, FileDiff, FileText, Globe, Plug, Terminal, Wrench } from 'lucide-react';
import { memo, useId, useState } from 'react';
import { openLink } from '../bridge/client';
import type { ToolItem } from '../bridge/types';
import { linkKind } from '../files/links';
import type { FileChange } from '../files/useFiles';
import { issueLabels, toolChanges } from './activitySummary';
import { ToolOutput } from './ToolOutput';
import { isRunningMcpTool, isWorkspaceRead } from './toolState';
import './ToolMessage.css';
import { RowMenu } from '../ui/RowMenu';

const kinds = {
  commandExecution: { icon: Terminal, title: 'Command' },
  fileChange: { icon: FileDiff, title: 'File changes' },
  webSearch: { icon: Globe, title: 'Search the web' },
  mcpToolCall: { icon: Plug, title: 'MCP tool' },
  dynamicToolCall: { icon: Wrench, title: 'Tool call' },
  collabAgentToolCall: { icon: Bot, title: 'Subagent' },
  subAgentActivity: { icon: Bot, title: 'Subagent' },
  subagentWait: { icon: Bot, title: 'Wait for subagents' },
  reasoning: { icon: Brain, title: 'Reasoning summary' },
} as const;
const toolKind = (kind: string) =>
  kinds[kind as keyof typeof kinds] ?? { icon: Wrench, title: 'Tool activity' as const };
const namedTool = (tool: ToolItem) => (tool.title.trim() && tool.title !== tool.kind ? tool.title : '');

export function toolLabel(tool: ToolItem, locale: Locale) {
  if (isWorkspaceRead(tool)) return translate(locale, 'Read workspace file');
  const activityPrefix = 'Subagent · ';
  if (tool.kind === 'subAgentActivity' && tool.title.startsWith(activityPrefix)) {
    return `${translate(locale, 'Subagent')} · ${tool.title.slice(activityPrefix.length)}`;
  }
  return translate(locale, namedTool(tool) || toolKind(tool.kind).title);
}

const statuses: Partial<Record<string, Message>> = {
  inProgress: 'Running',
  completed: 'Done',
  ...issueLabels,
  pending: 'Waiting',
  started: 'Started',
  interacted: 'Interacted',
};

export const ToolMessage = memo(function ToolMessage({
  tool,
  mcpProgress,
  inline = false,
  requestArchivedOutput = false,
  onDiff,
  onOpenFile,
  report,
}: {
  tool: ToolItem;
  mcpProgress?: string;
  inline?: boolean;
  requestArchivedOutput?: boolean;
  onDiff: (change: FileChange) => void;
  onOpenFile?: (href: string) => Promise<void>;
  report: (error: unknown) => void;
}) {
  const { locale, t } = useI18n();
  const [expanded, setExpanded] = useState(false);
  const id = useId();
  const [outputSelected, setOutputSelected] = useState(() => Boolean(tool.output_source) && !requestArchivedOutput);
  const outputOnRequest = Boolean(tool.output_source) && requestArchivedOutput;
  const outputId = outputOnRequest ? `${id}-output` : undefined;
  const kind = toolKind(tool.kind);
  const command = tool.kind === 'commandExecution';
  const reads = command && tool.changes.length === 0 ? tool.read_files : undefined;
  const readTitle =
    reads?.length === 1
      ? t('Read {file}', { file: reads[0].name })
      : reads?.length
        ? t('Read {count} files', { count: reads.length })
        : '';
  const name = namedTool(tool);
  const input = tool.input || (inline && command && name !== kind.title ? name : '');
  let title = readTitle || toolLabel(tool, locale);
  if (inline && command && !readTitle) {
    title = t('Command');
  } else if (inline && tool.kind === 'webSearch' && tool.input && tool.title.startsWith('Search the web · ')) {
    title = t(kind.title);
  }
  const waitStatus: Partial<Record<string, Message>> = { inProgress: 'Waiting', completed: 'Wait ended' };
  const status = (tool.kind === 'subagentWait' ? waitStatus[tool.status] : undefined) ?? statuses[tool.status];
  const Icon = readTitle || isWorkspaceRead(tool) ? FileText : kind.icon;
  const hasDetails = Boolean(
    input?.trim() ||
    tool.output.trim() ||
    tool.output_source ||
    tool.links?.length ||
    reads?.length ||
    (tool.kind === 'subAgentActivity' && tool.status === 'completed'),
  );
  const heading = (
    <>
      <Icon size={14} aria-hidden="true" />
      <span className="tool-title" title={title}>
        {title}
      </span>
      {status && <small className="tool-status">{t(status)}</small>}
      {hasDetails && !inline && <ChevronRight className="tool-chevron" size={13} aria-hidden="true" />}
    </>
  );
  return (
    <div
      className="tool"
      data-message-id={tool.id}
      data-tool-id={tool.id}
      data-kind={tool.kind}
      data-status={tool.status}
    >
      {hasDetails && !inline ? (
        <button
          type="button"
          className="tool-heading"
          aria-expanded={expanded}
          aria-controls={id}
          onClick={() => setExpanded((value) => !value)}
        >
          {heading}
        </button>
      ) : (
        <div className="tool-heading">{heading}</div>
      )}
      {isRunningMcpTool(tool) && mcpProgress && <ToolProgress text={mcpProgress} />}
      {hasDetails && (inline || expanded) && (
        <div className="tool-details" id={id}>
          {input && (
            <section>
              {(!inline || !command || readTitle) && (
                <h3>{command ? t('Command') : tool.kind === 'webSearch' ? t('Query') : t('Input')}</h3>
              )}
              <pre>{input}</pre>
            </section>
          )}
          {!!reads?.length && (
            <section>
              <h3>{t('Files')}</h3>
              <ul className="tool-read-files">
                {reads.map(({ path }) => {
                  const href = path.startsWith('/') ? path.split('/').map(encodeURIComponent).join('/') : '';
                  return (
                    <li key={path}>
                      {onOpenFile && linkKind(href) === 'file' ? (
                        <a
                          href={href}
                          onClick={(event) => {
                            event.preventDefault();
                            void onOpenFile(href).catch(report);
                          }}
                        >
                          <code>{path}</code>
                        </a>
                      ) : (
                        <code>{path}</code>
                      )}
                    </li>
                  );
                })}
              </ul>
            </section>
          )}
          {!!tool.links?.length && (
            <ul className="tool-links">
              {tool.links.map((link, index) => (
                <li key={`${link.url}:${index}`}>
                  <a
                    href={link.url}
                    title={link.url}
                    onClick={(event) => {
                      event.preventDefault();
                      void openLink(link.url).catch(report);
                    }}
                  >
                    {link.title || link.url}
                  </a>
                  <span className="tool-url">{link.url}</span>
                  {link.description && <p>{link.description}</p>}
                </li>
              ))}
            </ul>
          )}
          {outputOnRequest && (
            <button
              type="button"
              className="subtle tool-output-toggle"
              aria-expanded={outputSelected}
              aria-controls={outputId}
              onClick={() => setOutputSelected((value) => !value)}
            >
              {t(outputSelected ? 'Hide output' : 'View output')}
            </button>
          )}
          {outputOnRequest && !outputSelected ? (
            <div id={outputId} hidden />
          ) : (
            <ToolOutput
              key={
                tool.output_source
                  ? JSON.stringify([tool.output_source.session, tool.output_source.turn, tool.output_source.item])
                  : tool.id
              }
              id={outputId}
              tool={tool}
              report={report}
              onOpenFile={onOpenFile}
            />
          )}
        </div>
      )}
      {!!tool.changes.length && <ToolChanges changes={toolChanges(tool)} onDiff={onDiff} />}
    </div>
  );
});

export function ToolProgress({ text }: { text: string }) {
  return (
    <div className="tool-progress" role="status" title={text}>
      {text}
    </div>
  );
}

export function ToolChanges({
  changes,
  onDiff,
  pills = false,
}: {
  changes: readonly FileChange[];
  onDiff: (change: FileChange) => void;
  pills?: boolean;
}) {
  const { t } = useI18n();
  return (
    <div
      className={pills ? 'tool-changes tool-change-pills' : 'tool-changes'}
      role="group"
      aria-label={t('File changes')}
    >
      {changes.every((change) => change.source === 'command') && <small>{t('Workspace changes during command')}</small>}
      {changes.map((change) => {
        const open = () => onDiff(change);
        return (
          <RowMenu key={change.path} items={[{ label: t('View changes'), action: open }]}>
            <button className="diff-link" type="button" title={pills ? change.path : undefined} onClick={open}>
              <FileDiff size={14} aria-hidden="true" />
              <span>{change.path}</span>
            </button>
          </RowMenu>
        );
      })}
    </div>
  );
}
