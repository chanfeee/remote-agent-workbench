import { useI18n } from '../i18n';
import { Check, Copy } from 'lucide-react';
import { memo, useEffect, useMemo, useState, type ReactNode } from 'react';
import type { TurnState } from '../bridge/session';
import type { FileChange } from '../files/useFiles';
import { IconButton } from '../ui/controls';
import { questionReplyId } from './AsyncQuestions';
import { MessageView, type PlanChoice } from './MessageView';
import type { Message } from './state';
import { clockTime, duration, fullTime } from './time';

type TurnGroup = {
  visibleMessages: Set<Message>;
  firstUserId?: string;
  answerText?: string;
  hasFinalAnswer?: boolean;
};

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
  onOpenFile?: (href: string) => Promise<void>;
  onPlan?: (message: Message, choice: PlanChoice) => void;
  activePlan?: string;
  revisingPlan?: boolean;
  report: (error: unknown) => void;
}) {
  const { groups, replies } = useMemo(() => {
    const turnIds = new Set(Object.keys(turns));
    const groups = new Map<string, TurnGroup>();
    for (const id of turnIds) groups.set(id, { visibleMessages: new Set() });
    const replies = new Map<string, string>();
    const questions = new Set<string>();
    const replyRows = new Map<string, { message: Message; group: TurnGroup }[]>();
    for (const message of messages) {
      const id = message.turn ?? message.id;
      if (message.turn) turnIds.add(id);
      const group: TurnGroup = groups.get(id) ?? { visibleMessages: new Set() };
      group.visibleMessages.add(message);
      groups.set(id, group);
      if (message.delivery === 'async' && message.questions?.length) questions.add(questionReplyId(message.id));
      if (message.role === 'user') {
        group.firstUserId ??= message.id;
        if (message.clientId) {
          replies.set(message.clientId, message.text);
          if (message.clientId.startsWith('question:')) {
            const rows = replyRows.get(message.clientId) ?? [];
            rows.push({ message, group });
            replyRows.set(message.clientId, rows);
          }
        }
      } else if (!message.tool && message.text && (!group.hasFinalAnswer || message.phase === 'final_answer')) {
        group.answerText = message.text;
        group.hasFinalAnswer = message.phase === 'final_answer';
      }
    }
    // A reply may already be loaded when its question arrives in an older page.
    for (const id of questions) {
      for (const { message, group } of replyRows.get(id) ?? []) group.visibleMessages.delete(message);
    }
    // Native turn IDs sort chronologically, including empty stopped/failed
    // turns. Messages without turns keep their insertion order at the end.
    return {
      groups: [...turnIds]
        .sort((a, b) => a.localeCompare(b))
        .map((id) => [id, groups.get(id)!] as const)
        .concat([...groups].filter(([id]) => !turnIds.has(id))),
      replies,
    };
  }, [messages, turns]);
  return (
    <>
      {groups.map(([id, { firstUserId, visibleMessages, answerText }]) => {
        const turn = turns[id];
        return (
          <section className="conversation-turn" key={id} data-turn-id={turn ? id : undefined}>
            {Array.from(visibleMessages, (message) => {
              const hasQuestions = message.delivery === 'async' && !!message.questions?.length;
              const isActivePlan = !!message.plan && message.id === activePlan;
              return (
                <MessageView
                  key={message.id}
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
