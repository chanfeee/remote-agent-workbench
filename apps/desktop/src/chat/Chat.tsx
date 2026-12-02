import { ErrorText } from '../i18n/controls';
import { translate, useI18n } from '../i18n';
import { Activity, RotateCcw } from 'lucide-react';
import { useCallback, useRef, useState } from 'react';
import type { SessionAction } from '../bridge/session';
import type { FileChange } from '../files/useFiles';
import type { SlashCommand, SlashCommandHandler } from './commands';
import { Empty, IconButton } from '../ui/controls';
import { UsageStrip } from '../usage/UsageStrip';
import { changeMode } from './composer/actions';
import { Composer } from './composer/Composer';
import { Conversation, Working } from './Conversation';
import { Questions } from './Questions';
import { MessageEditor, startEdit } from './MessageEditor';
import { questionReplyId } from './AsyncQuestions';
import { SessionStatus } from './SessionStatus';
import type { PlanChoice } from './MessageView';
import type { ChatState, ChatUpdate, Message } from './state';
import { useConversationScroll } from './useConversationScroll';
export function Chat({
  chat,
  fileContext,
  update,
  onAction,
  onResume,
  onFreshPlan,
  onHistory,
  onRevert,
  onReloadEdit,
  onDiff,
  onOpenFile,
  onOpenJobs,
  commands,
  onCommand,
  report,
}: {
  chat: ChatState | undefined;
  fileContext?: string;
  update: ChatUpdate;
  onAction: (action: SessionAction) => Promise<void>;
  onResume: () => void;
  onFreshPlan: (chat: ChatState, plan: Message) => Promise<void>;
  onHistory: (active?: () => boolean) => Promise<void>;
  onRevert: (turn: string) => Promise<void>;
  onReloadEdit: () => Promise<void>;
  onDiff: (change: FileChange) => void;
  onOpenFile?: (href: string) => Promise<void>;
  onOpenJobs?: (server: string, thread: string) => void;
  commands?: readonly SlashCommand[];
  onCommand?: SlashCommandHandler;
  report: (error: unknown) => void;
}) {
  const { locale, t } = useI18n();
  const { scroll, messages, onScroll, pauseFollow, followLatest } = useConversationScroll(
    chat,
    update,
    onHistory,
    report,
  );
  const latest = useRef(chat);
  latest.current = chat;
  // Reject a second click before React renders the disabled controls.
  const pendingPlan = useRef(false);
  const [choosingPlan, setChoosingPlan] = useState(false);
  const [revisingPlan, setRevisingPlan] = useState<string | null>(null);
  const [statusOpen, setStatusOpen] = useState(false);
  const choosePlan = useCallback(
    async (message: Message, choice: PlanChoice) => {
      const current = latest.current;
      if (!current || current.turn || current.closed || current.environment.status !== 'ready' || pendingPlan.current)
        return;
      pendingPlan.current = true;
      setChoosingPlan(true);
      try {
        if (choice === 'fresh') {
          await onFreshPlan(current, message);
          return;
        }
        const mode = choice === 'revise' ? 'plan' : 'code';
        await changeMode(current, mode, onAction);
        update({ composerMode: mode });
        if (choice === 'revise') {
          setRevisingPlan(message.id);
        } else {
          followLatest();
          await onAction({ action: 'submit', text: 'Implement the plan.' });
        }
      } catch (error) {
        report(error);
      } finally {
        pendingPlan.current = false;
        setChoosingPlan(false);
      }
    },
    [onAction, onFreshPlan, update, report, followLatest],
  );
  const execute = useCallback(
    async (action: SessionAction) => {
      if (
        action.action === 'submit' ||
        action.action === 'steer' ||
        (action.action === 'goal' && action.goal.action === 'set')
      )
        followLatest();
      await onAction(action);
    },
    [onAction, followLatest],
  );
  const editMessage = useCallback((message: Message) => update((current) => startEdit(current, message.id)), [update]);
  const answerQuestion = useCallback(
    async (message: Message, text: string) => {
      const current = latest.current;
      if (!current) return;
      const client_id = questionReplyId(message.id);
      await execute(
        current.turn ? { action: 'steer', turn: current.turn, text, client_id } : { action: 'submit', text, client_id },
      );
    },
    [execute],
  );
  const showStatus = useCallback(() => setStatusOpen(true), []);
  if (!chat) return null;
  const editReady = chat.environment.status === 'ready' && !chat.closed && !chat.turn && chat.goal?.status !== 'active';
  const editor = chat.edit ? (
    <MessageEditor
      edit={chat.edit}
      update={update}
      enabled={editReady}
      onRevert={onRevert}
      onReload={onReloadEdit}
      onSend={(text, clientId) => execute({ action: 'submit', text, client_id: clientId })}
    />
  ) : null;
  const ready = chat.environment.status === 'ready';
  const latestPlan = chat.messages.filter((message) => message.plan || message.role === 'user').at(-1);
  const canChoosePlan = latestPlan?.plan && !chat.turn && !choosingPlan && !chat.closed && !chat.edit && ready;
  const revision = Boolean(
    latestPlan?.plan && latestPlan.id === revisingPlan && chat.composerMode === 'plan' && !chat.turn,
  );
  return (
    <section className="chat" aria-label={t('Conversation')}>
      <div
        className="chat-scroll"
        ref={scroll}
        onScroll={onScroll}
        onWheelCapture={(event) => {
          if (event.deltaY) pauseFollow();
        }}
        onTouchMoveCapture={pauseFollow}
      >
        <div className="messages" ref={messages}>
          {(chat.historyLoading || (!chat.historyReady && !chat.historyError && !chat.closed)) && (
            <small className="load-history" role="status">
              {t('Loading history…')}
            </small>
          )}
          {chat.historyError && (
            <button
              className="subtle load-history"
              disabled={!!chat.edit || chat.historyLoading}
              onClick={() => void onHistory().catch(report)}
            >
              {t('Retry loading history')}
            </button>
          )}
          <ErrorText message={chat.historyError?.message} />
          {chat.historyReady && chat.messages.length === 0 && Object.keys(chat.turns).length === 0 && !chat.turn && (
            <Empty title={t('What would you like to work on?')} detail={`${chat.server} · ${chat.session.cwd}`} />
          )}
          <Conversation
            messages={chat.messages}
            mcpProgress={chat.mcpProgress}
            activeTurn={chat.turn}
            editing={chat.edit?.id}
            editor={editor}
            onEdit={editReady && !chat.edit ? editMessage : undefined}
            onAnswer={ready && !chat.closed && !chat.edit ? answerQuestion : undefined}
            turns={chat.turns}
            activePlan={latestPlan?.plan ? latestPlan.id : undefined}
            revisingPlan={revision}
            onDiff={onDiff}
            onCommandDisclosure={pauseFollow}
            onOpenFile={onOpenFile}
            report={report}
            onPlan={canChoosePlan ? choosePlan : undefined}
          />
          {chat.edit && !chat.messages.some((m) => m.id === chat.edit?.id) && editor}
          {chat.plan && (
            <details className="plan-steps" open>
              <summary>{t('Plan progress')}</summary>
              {chat.plan.explanation && <p>{chat.plan.explanation}</p>}
              <ol>
                {chat.plan.steps.map((step, index) => (
                  <li key={index} data-status={step.status}>
                    {step.step}
                  </li>
                ))}
              </ol>
            </details>
          )}
          {chat.turn && <Working turn={chat.turns[chat.turn]} waiting={chat.questions.length > 0} />}
          <Questions questions={chat.questions} onAction={onAction} />
          <ErrorText message={chat.warning} />
        </div>
      </div>
      {chat.environment.status === 'action_required' && !chat.closed && (
        <div className="environment-alert" role="alert">
          <span>{translate(locale, chat.environment.message)}</span>
          <button
            onClick={() => {
              void onAction({ action: 'retry' }).catch(report);
            }}
          >
            {t('Retry')}
          </button>
          {onOpenJobs && chat.environment.message.includes('Check Jobs') && (
            <button onClick={() => onOpenJobs(chat.server, chat.session.id)}>{t('Open Jobs')}</button>
          )}
        </div>
      )}
      {chat.closed ? (
        <div className="closed-session">
          <span>{t('This session is closed.')}</span>
          <IconButton label={t('Session status (/status)')} onClick={() => setStatusOpen(true)}>
            <Activity size={16} />
          </IconButton>
          <button onClick={onResume}>
            <RotateCcw size={14} />
            {t('Resume session')}
          </button>
        </div>
      ) : (
        <Composer
          fileContext={fileContext}
          sessionId={chat.session.id}
          references={chat.draftReferences}
          setReferences={(draftReferences) =>
            update((current) => (current.draft === chat.draft ? { ...current, draftReferences } : current))
          }
          preparing={choosingPlan || Boolean(chat.edit)}
          onCancelPlanRevision={revision ? () => setRevisingPlan(null) : undefined}
          chat={{
            ...chat,
            ready,
            canReconnect:
              chat.environment.status === 'action_required' &&
              ['RECOVERY_RETRIES_EXHAUSTED', 'MCP_CONFIGURATION_INVALID', 'MCP_NAME_CONFLICT'].includes(
                chat.environment.code,
              ),
          }}
          setDraft={(draft, expected) =>
            update((current) => ({
              ...current,
              draft: expected === undefined || current.draft === expected ? draft : current.draft,
            }))
          }
          setComposerMode={(composerMode) => update({ composerMode })}
          onAction={execute}
          onStatus={showStatus}
          commands={commands}
          onCommand={onCommand}
          details={<UsageStrip chat={chat} update={update} onDetails={showStatus} />}
        />
      )}
      {statusOpen && <SessionStatus chat={chat} update={update} report={report} onClose={() => setStatusOpen(false)} />}
    </section>
  );
}
