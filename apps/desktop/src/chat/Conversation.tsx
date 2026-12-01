import { useI18n } from '../i18n';
import { Check, Copy } from 'lucide-react';
import { memo, useCallback, useEffect, useMemo, useState, type ReactNode } from 'react';
import type { TurnState } from '../bridge/session';
import type { ToolItem } from '../bridge/types';
import type { FileChange } from '../files/useFiles';
import { IconButton } from '../ui/controls';
import { questionReplyId } from './AsyncQuestions';
import { CommandGroup, commandActivity, type CommandActivity } from './CommandGroup';
import { MessageView, type PlanChoice } from './MessageView';
import type { Message } from './state';
import { clockTime, duration, fullTime } from './time';
import { isRunningMcpTool } from './toolState';

type TurnGroup = {
  rows: TurnRow[];
  legacy?: boolean;
  activity?: ActivityRow;
  firstUserId?: string;
  answerText?: string;
  hasFinalAnswer?: boolean;
};

type ActivityRow = {
  tools: ToolItem[];
  changes?: ToolItem[];
  runningMcpTools?: ToolItem[];
  counts: Record<CommandActivity, number>;
  statuses: Set<string>;
};
type TurnRow = Message | ActivityRow;

function appendTurnRow(group: TurnGroup, message: Message, category: CommandActivity | undefined) {
  if (!category || !message.tool) {
    group.rows.push(message);
    group.activity = undefined;
    return;
  }
  const tool = message.tool;
  if (!group.activity) {
    group.activity = {
      tools: [],
      counts: { command: 0, read: 0, web: 0 },
      statuses: new Set(),
    };
    group.rows.push(group.activity);
  }
  const activity = group.activity;
  activity.tools.push(tool);
  if (tool.changes.length) (activity.changes ??= []).push(tool);
  if (isRunningMcpTool(tool)) (activity.runningMcpTools ??= []).push(tool);
  activity.statuses.add(tool.status);
  activity.counts[category] += category === 'read' ? tool.read_files?.length || 1 : 1;
}

function activityChoice(row: ActivityRow, choices: ReadonlyMap<string, boolean> | undefined) {
  let anchor = row.tools[0].id;
  let expanded = false;
  let matchedChoices: string[] | undefined;
  if (choices) {
    for (const tool of row.tools) {
      const choice = choices.get(tool.id);
      if (choice === undefined) continue;
      if (!matchedChoices || (choice && !expanded)) {
        anchor = tool.id;
        expanded = choice;
      }
      (matchedChoices ??= []).push(tool.id);
    }
  }
  return { anchor, expanded, matchedChoices };
}

export const Conversation = memo(function Conversation({
  messages,
  mcpProgress,
  activeTurn,
  onEdit,
  onAnswer,
  editing,
  editor,
  turns,
  onDiff,
  onCommandDisclosure,
  onOpenFile,
  onPlan,
  activePlan,
  revisingPlan,
  report,
}: {
  messages: Message[];
  mcpProgress?: ReadonlyMap<string, string>;
  activeTurn?: string | null;
  onEdit?: (message: Message) => void;
  onAnswer?: (message: Message, text: string) => Promise<void>;
  editing?: string;
  editor?: ReactNode;
  turns: Record<string, TurnState>;
  onDiff: (change: FileChange) => void;
  onCommandDisclosure?: () => void;
  onOpenFile?: (href: string) => Promise<void>;
  onPlan?: (message: Message, choice: PlanChoice) => void;
  activePlan?: string;
  revisingPlan?: boolean;
  report: (error: unknown) => void;
}) {
  // Anchor a manual choice to a tool so it survives appends and older history
  // being loaded ahead of the first command in the same group.
  const [disclosures, setDisclosures] = useState<ReadonlyMap<string | null, ReadonlyMap<string, boolean>>>(new Map());
  const toggleCommands = useCallback(
    (turn: string | null, anchor: string, expanded: boolean, choices?: string[]) => {
      onCommandDisclosure?.();
      setDisclosures((previous) => {
        const updated = new Map(previous);
        const turnChoices = new Map(updated.get(turn));
        for (const id of choices ?? []) turnChoices.delete(id);
        turnChoices.set(anchor, expanded);
        updated.set(turn, turnChoices);
        return updated;
      });
    },
    [onCommandDisclosure],
  );
  const { groups, replies, hiddenReplies } = useMemo(() => {
    const turnIds = new Set(Object.keys(turns));
    const groups = new Map<string, TurnGroup>();
    for (const id of turnIds) groups.set(id, { rows: [] });
    const replies = new Map<string, string>();
    const questions = new Set<string>();
    const replyRows = new Map<string, Message[]>();
    const seenMessages = new Set<Message>();
    let legacyActivity: string | undefined;
    for (const message of messages) {
      if (seenMessages.has(message)) continue;
      seenMessages.add(message);
      const category = message.role === 'assistant' ? commandActivity(message.tool) : undefined;
      const id = message.turn || (category && legacyActivity) || `legacy:${message.id}`;
      legacyActivity = !message.turn && category ? id : undefined;
      if (message.turn) turnIds.add(id);
      const group: TurnGroup = groups.get(id) ?? { rows: [], legacy: !message.turn };
      appendTurnRow(group, message, category);
      groups.set(id, group);
      if (message.delivery === 'async' && message.questions?.length) questions.add(questionReplyId(message.id));
      if (message.role === 'user') {
        group.firstUserId ??= message.id;
        if (message.clientId) {
          replies.set(message.clientId, message.text);
          if (message.clientId.startsWith('question:')) {
            const rows = replyRows.get(message.clientId) ?? [];
            rows.push(message);
            replyRows.set(message.clientId, rows);
          }
        }
      } else if (!message.tool && message.text && (!group.hasFinalAnswer || message.phase === 'final_answer')) {
        group.answerText = message.text;
        group.hasFinalAnswer = message.phase === 'final_answer';
      }
    }
    // A reply may already be loaded when its question arrives in an older page.
    const hiddenReplies = new Set<Message>();
    for (const id of questions) {
      for (const message of replyRows.get(id) ?? []) hiddenReplies.add(message);
    }
    // Native turn IDs sort chronologically, including empty stopped/failed
    // turns. Messages without turns keep their insertion order at the end.
    return {
      groups: [...turnIds]
        .sort((a, b) => a.localeCompare(b))
        .map((id) => [id, groups.get(id)!] as const)
        .concat([...groups].filter(([id]) => !turnIds.has(id))),
      replies,
      hiddenReplies,
    };
  }, [messages, turns]);
  return (
    <>
      {groups.map(([id, { firstUserId, rows, answerText, legacy }]) => {
        const turn = turns[id];
        // A legacy run may acquire an earlier item when old history is merged.
        // Use the selected tool as its section key as well as its disclosure key.
        const scope = legacy ? null : id;
        const choices = disclosures.get(scope);
        const first = rows[0];
        const legacyChoice = legacy && first && 'tools' in first ? activityChoice(first, choices) : undefined;
        const sectionKey = legacyChoice ? `legacy:${legacyChoice.anchor}` : id;
        return (
          <section className="conversation-turn" key={sectionKey} data-turn-id={turn ? id : undefined}>
            {rows.map((message) => {
              if ('tools' in message) {
                const { anchor, expanded, matchedChoices } = legacyChoice ?? activityChoice(message, choices);
                return (
                  <CommandGroup
                    key={`commands:${anchor}`}
                    turn={scope}
                    anchor={anchor}
                    choices={matchedChoices}
                    tools={message.tools}
                    counts={message.counts}
                    changes={message.changes}
                    runningMcpTools={message.runningMcpTools}
                    statuses={message.statuses}
                    mcpProgress={activeTurn === id ? mcpProgress : undefined}
                    expanded={expanded}
                    onToggle={toggleCommands}
                    onDiff={onDiff}
                    onOpenFile={onOpenFile}
                    report={report}
                  />
                );
              }
              if (hiddenReplies.has(message)) return null;
              const hasQuestions = message.delivery === 'async' && !!message.questions?.length;
              const isActivePlan = !!message.plan && message.id === activePlan;
              return (
                <MessageView
                  key={`message:${message.id}`}
                  message={message}
                  mcpProgress={activeTurn === message.turn ? mcpProgress?.get(message.id) : undefined}
                  editor={editing === message.id ? editor : undefined}
                  onEdit={message.id === firstUserId && message.canEdit !== false ? onEdit : undefined}
                  onAnswer={hasQuestions ? onAnswer : undefined}
                  questionReply={hasQuestions ? replies.get(questionReplyId(message.id)) : undefined}
                  onDiff={onDiff}
                  onOpenFile={onOpenFile}
                  report={report}
                  activePlan={isActivePlan}
                  revisingPlan={isActivePlan && revisingPlan}
                  onPlan={isActivePlan ? onPlan : undefined}
                />
              );
            })}
            {turn && turn.status !== 'inProgress' && <TurnFooter turn={turn} answer={answerText} report={report} />}
          </section>
        );
      })}
    </>
  );
});
const TurnFooter = memo(function TurnFooter({
  turn,
  answer,
  report,
}: {
  turn: TurnState;
  answer: string | undefined;
  report: (error: unknown) => void;
}) {
  const { t } = useI18n();
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (copied) {
      const timer = setTimeout(() => setCopied(false), 1200);
      return () => clearTimeout(timer);
    }
  }, [copied]);
  const timing = turn.timing;
  const elapsed = timing.duration_ms == null ? null : duration(timing.duration_ms / 1000);
  return (
    <div className="turn-footer" aria-label={t('Turn details')}>
      {answer && (
        <IconButton
          label={t('Copy response')}
          onClick={() => {
            void navigator.clipboard
              .writeText(answer)
              .then(() => setCopied(true))
              .catch(report);
          }}
        >
          {copied ? <Check size={13} /> : <Copy size={13} />}
        </IconButton>
      )}
      {timing.completed_at != null && (
        <time dateTime={new Date(timing.completed_at * 1000).toISOString()} title={fullTime(timing.completed_at)}>
          {clockTime(timing.completed_at)}
        </time>
      )}
      {elapsed && (
        <span>
          {timing.completed_at != null ? '· ' : ''}
          {t('Worked for {duration}', { duration: elapsed })}
        </span>
      )}
      {turn.status !== 'completed' && <span>{turn.status === 'interrupted' ? t('· Stopped') : t('· Failed')}</span>}
    </div>
  );
});
export function Working({ turn, waiting }: { turn: TurnState | undefined; waiting: boolean }) {
  const { t } = useI18n();
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  const started = turn?.timing.started_at;
  return (
    <div className="working" role="status">
      <span className="pulse" />
      {waiting ? t('Waiting for your input') : t('Working')}
      {started != null && <span>· {duration(now / 1000 - started)}</span>}
    </div>
  );
}
