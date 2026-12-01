import { translate, useI18n, type Message } from '../i18n';
import { Bot, Brain, ChevronRight, FileDiff, FileText, Globe, Plug, Terminal, Wrench } from 'lucide-react';
import { memo, useId, useState } from 'react';
import { openLink } from '../bridge/client';
import type { ToolItem } from '../bridge/types';
import type { FileChange } from '../files/useFiles';
import { ToolOutput } from './ToolOutput';
import { isRunningMcpTool } from './toolState';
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
const statuses: Partial<Record<string, Message>> = {
  inProgress: 'Running',
  completed: 'Done',
  failed: 'Failed',
  declined: 'Declined',
  cancelled: 'Cancelled',
  canceled: 'Cancelled',
  interrupted: 'Interrupted',
  pending: 'Waiting',
  started: 'Started',
  interacted: 'Interacted',
};

export const ToolMessage = memo(function ToolMessage({
  tool,
  mcpProgress,
  onDiff,
  onOpenFile,
  report,
}: {
  tool: ToolItem;
  mcpProgress?: string;
  onDiff: (change: FileChange) => void;
  onOpenFile?: (href: string) => Promise<void>;
  report: (error: unknown) => void;
}) {
  const { locale, t } = useI18n();
  const [expanded, setExpanded] = useState(false);
  const id = useId();
  const kind = kinds[tool.kind as keyof typeof kinds] ?? { icon: Wrench, title: 'Tool activity' as const };
  const reads = tool.kind === 'commandExecution' && tool.changes.length === 0 ? tool.read_files : undefined;
  const readTitle =
    reads?.length === 1
      ? t('Read {file}', { file: reads[0].name })
      : reads?.length
        ? t('Read {count} files', { count: reads.length })
        : '';
  const activityPrefix = 'Subagent · ';
  let title =
    readTitle || (tool.title.trim() && tool.title !== tool.kind ? translate(locale, tool.title) : t(kind.title));
  if (tool.kind === 'subAgentActivity' && tool.title.startsWith(activityPrefix)) {
    title = `${t('Subagent')} · ${tool.title.slice(activityPrefix.length)}`;
  }
  const waitStatus: Partial<Record<string, Message>> = { inProgress: 'Waiting', completed: 'Wait ended' };
  const status = (tool.kind === 'subagentWait' ? waitStatus[tool.status] : undefined) ?? statuses[tool.status];
  const Icon = readTitle ? FileText : kind.icon;
  const hasDetails = Boolean(
    tool.input?.trim() ||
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
      {hasDetails && <ChevronRight className="tool-chevron" size={13} aria-hidden="true" />}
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
      {hasDetails ? (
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
      {isRunningMcpTool(tool) && mcpProgress && (
        <div className="tool-progress" role="status" title={mcpProgress}>
          {mcpProgress}
        </div>
      )}
      {hasDetails && expanded && (
        <div className="tool-details" id={id}>
          {tool.input && (
            <section>
              <h3>
                {tool.kind === 'commandExecution' ? t('Command') : tool.kind === 'webSearch' ? t('Query') : t('Input')}
              </h3>
              <pre>{tool.input}</pre>
            </section>
          )}
          {!!reads?.length && (
            <section>
              <h3>{t('Files')}</h3>
              <ul className="tool-read-files">
                {reads.map(({ path }) => (
                  <li key={path}>
                    <code>{path}</code>
                  </li>
                ))}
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
          <ToolOutput
            key={
              tool.output_source
                ? JSON.stringify([tool.output_source.session, tool.output_source.turn, tool.output_source.item])
                : tool.id
            }
            tool={tool}
            report={report}
            onOpenFile={onOpenFile}
          />
        </div>
      )}
      {tool.changes.length > 0 && (
        <div className="tool-changes" role="group" aria-label={t('File changes')}>
          {tool.kind === 'commandExecution' && <small>{t('Workspace changes during command')}</small>}
          {tool.changes.map((change) => (
            <RowMenu
              key={change.path}
              items={[
                {
                  label: t('View changes'),
                  action: () => onDiff(tool.kind === 'commandExecution' ? { ...change, source: 'command' } : change),
                },
              ]}
            >
              <button
                className="diff-link"
                onClick={() => onDiff(tool.kind === 'commandExecution' ? { ...change, source: 'command' } : change)}
              >
                <FileDiff size={14} aria-hidden="true" />
                <span>{change.path}</span>
              </button>
            </RowMenu>
          ))}
        </div>
      )}
    </div>
  );
});
