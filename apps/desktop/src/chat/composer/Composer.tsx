import { ErrorText } from '../../i18n/controls';
import { useI18n } from '../../i18n';
import { Activity, ArrowUp, Image, ListTodo, Square, X } from 'lucide-react';
import type { ReactNode } from 'react';
import { useLayoutEffect, useRef, useState } from 'react';
import { failure } from '../../bridge/client';
import type { ComposerMode, SessionAction } from '../../bridge/session';
import { IconButton } from '../../ui/controls';
import { commandInput, suggestions, type CommandName } from '../commands';
import { changeMode } from './actions';
import { GoalProgress } from './GoalProgress';
import type { ComposerState } from './model';
import { SettingsMenu, type SettingsMenuName } from './SettingsMenu';
import { hasImage, hasImageItem, useAttachments } from './useAttachments';
import { useFileCompletion } from './useFileCompletion';
export function Composer({
  chat,
  fileContext,
  setDraft,
  setComposerMode,
  preparing = false,
  ownsSubmissionDraft = false,
  focusRequest,
  onCancelPlanRevision,
  errorMessage,
  details,
  onAction,
  onStatus,
}: {
  chat: ComposerState;
  fileContext?: string;
  setDraft: (text: string, expected?: string) => void;
  setComposerMode: (mode: ComposerMode) => void;
  preparing?: boolean;
  ownsSubmissionDraft?: boolean;
  focusRequest?: number;
  onCancelPlanRevision?: () => void;
  errorMessage?: string | null;
  details?: ReactNode;
  onAction: (action: SessionAction) => Promise<void>;
  onStatus: () => void;
}) {
  const { t } = useI18n();
  const input = useRef<HTMLTextAreaElement>(null);
  const area = useRef<HTMLDivElement>(null);
  const attachments = useAttachments(fileContext, area);
  const completion = useFileCompletion(fileContext, chat.draft, input, setDraft);
  const hasMessage = !!chat.draft.trim() || attachments.files.length > 0;
  const composing = useRef(false);
  const pending = useRef(false);
  const [operation, setOperation] = useState<'action' | 'recoveryMessage' | null>(null);
  const busy = operation !== null;
  const [error, setError] = useState<string | null>(null);
  const [menu, setMenu] = useState<SettingsMenuName | null>(null);
  const [dismissed, setDismissed] = useState(false);
  const [selected, setSelected] = useState(0);
  const available = dismissed ? [] : suggestions(chat.draft);
  const ready = chat.ready;
  const settingDisabled = busy || preparing || Boolean(chat.turn) || !ready;
  const newGoal = chat.composerMode === 'goal' && (!chat.goal || chat.goal.status === 'complete');
  const canSend = ready || (chat.canReconnect === true && !newGoal);
  const reconnectingMessage = operation === 'recoveryMessage' && !ready;
  const revisingPlan = Boolean(onCancelPlanRevision);
  useLayoutEffect(() => {
    if (focusRequest !== undefined || revisingPlan) input.current?.focus();
  }, [focusRequest, revisingPlan]);
  useLayoutEffect(() => {
    const element = input.current;
    if (!element) return;
    element.style.height = '0px';
    element.style.height = `${Math.min(184, element.scrollHeight)}px`;
  }, [chat.draft]);
  const execute = async (run: () => Promise<void>, kind: 'action' | 'recoveryMessage' = 'action') => {
    if (pending.current) throw new Error('Another operation is in progress.');
    pending.current = true;
    setOperation(kind);
    setError(null);
    try {
      await run();
    } catch (error) {
      if (!ownsSubmissionDraft) setError(failure(error).message);
      throw error;
    } finally {
      pending.current = false;
      setOperation(null);
    }
  };
  const perform = (action: SessionAction) => execute(() => onAction(action));
  const cancelMessage = () => {
    void onAction({ action: 'interrupt', turn: chat.turn ?? '' }).catch((error) => setError(failure(error).message));
  };
  const setMode = (mode: ComposerMode) =>
    execute(async () => {
      await changeMode(chat, mode, onAction);
      setComposerMode(mode);
    });
  const command = async (name: CommandName, argument = '') => {
    if (name !== 'status' && settingDisabled) {
      setError('Wait for the current operation before changing session settings.');
      return;
    }
    if (name === 'status') onStatus();
    else if (name === 'plan') await setMode(chat.composerMode === 'plan' ? 'code' : 'plan');
    else if (name === 'goal') await setMode('goal');
    else setMenu(name === 'permissions' ? 'permissions' : 'model');
    setDraft(name === 'goal' ? argument : '', chat.draft);
    setDismissed(true);
  };
  const submit = async () => {
    if (pending.current || preparing || attachments.pending || !hasMessage) return;
    const parsed = commandInput(chat.draft);
    if (parsed) {
      await command(parsed.name, parsed.argument);
      return;
    }
    if (!canSend) return;
    const paths = attachments.files;
    const references = paths.map((path) => `@${path}`).join(' ');
    const text = [chat.draft.trim(), references].filter(Boolean).join('\n\n');
    await execute(
      async () => {
        if (newGoal) {
          await onAction({ action: 'goal', goal: { action: 'set', objective: text, token_budget: null } });
          if (!ownsSubmissionDraft) setDraft('', chat.draft);
        } else {
          await onAction(chat.turn ? { action: 'steer', turn: chat.turn, text } : { action: 'submit', text });
          if (paths.length && !ownsSubmissionDraft) setDraft('', chat.draft);
        }
        attachments.remove(paths);
        input.current?.focus();
      },
      !ready && !chat.turn && !ownsSubmissionDraft ? 'recoveryMessage' : 'action',
    );
  };
  return (
    <div className="composer-wrap">
      {chat.goal && (
        <GoalProgress
          goal={chat.goal}
          running={Boolean(chat.turn)}
          planning={chat.settings.mode === 'plan'}
          busy={busy}
          ready={ready}
          perform={perform}
          onNewGoal={async () => {
            await setMode('goal');
            input.current?.focus();
          }}
        />
      )}
      <div
        className="composer"
        ref={area}
        data-composer-drop={fileContext ? '' : undefined}
        onDragOver={(event) => {
          if (fileContext && (hasImageItem(event.dataTransfer) || event.dataTransfer.types.includes('Files'))) {
            event.preventDefault();
            event.dataTransfer.dropEffect = 'copy';
          }
        }}
        onDrop={(event) => {
          if (!fileContext || !event.dataTransfer.files.length) return;
          event.preventDefault();
          void attachments.upload(Array.from(event.dataTransfer.files));
        }}
      >
        {onCancelPlanRevision && (
          <div className="plan-revision" role="status">
            <ListTodo size={15} />
            <span>
              <strong>{t('Refine this plan')}</strong>
              <small>{t('Describe what you’d like to change.')}</small>
            </span>
            <IconButton label={t('Cancel plan revision')} onClick={onCancelPlanRevision}>
              <X size={14} />
            </IconButton>
          </div>
        )}
        {completion.menu}
        {!!attachments.files.length && (
          <div className="composer-attachments" aria-label={t('Attached images')}>
            {attachments.files.map((path) => (
              <span className="composer-attachment" key={path}>
                <Image size={14} aria-hidden="true" />
                <span title={path}>
                  {path
                    .split('/')
                    .at(-1)
                    ?.replace(/^\d+-[a-f0-9-]{36}-/, '')}
                </span>
                <IconButton label={t('Remove attached image')} onClick={() => attachments.remove([path])}>
                  <X size={12} />
                </IconButton>
              </span>
            ))}
          </div>
        )}
        {attachments.pending && (
          <small className="composer-uploading" role="status">
            {t('Uploading images…')}
          </small>
        )}
        {!completion.controls && available.length > 0 && (
          <div className="slash-menu" role="listbox" id="composer-commands" aria-label={t('Commands')}>
            {available.map((item, index) => (
              <button
                type="button"
                role="option"
                id={`command-${item.name}`}
                aria-selected={index === selected}
                key={item.name}
                onMouseDown={(event) => event.preventDefault()}
                onMouseEnter={() => setSelected(index)}
                onClick={() => {
                  void command(item.name).catch(() => {});
                }}
              >
                <strong>/{item.name}</strong>
                <span>{t(item.description)}</span>
              </button>
            ))}
          </div>
        )}
        <textarea
          ref={input}
          aria-label={t('Message Codex')}
          rows={1}
          placeholder={
            revisingPlan
              ? t('What would you like to change in the plan?')
              : newGoal
                ? t('Describe a goal…')
                : chat.composerMode === 'plan'
                  ? t('What would you like to plan?')
                  : chat.turn
                    ? t('Ask for follow-up changes…')
                    : t('Ask Codex to build, fix or explore…')
          }
          aria-controls={completion.controls ?? (available.length ? 'composer-commands' : undefined)}
          aria-expanded={Boolean(completion.controls || available.length)}
          aria-autocomplete="list"
          aria-activedescendant={
            completion.selected ?? (available[selected] ? `command-${available[selected].name}` : undefined)
          }
          value={chat.draft}
          onSelect={(event) => completion.selection(event.currentTarget)}
          onFocus={(event) => completion.selection(event.currentTarget)}
          onBlur={completion.dismiss}
          onPaste={(event) => {
            if (!fileContext) return;
            const images = Array.from(event.clipboardData.items)
              .filter((item) => item.kind === 'file' && item.type.startsWith('image/'))
              .flatMap((item) => item.getAsFile() ?? []);
            const files = images.length ? images : Array.from(event.clipboardData.files);
            if (!hasImage(files)) return;
            event.preventDefault();
            void attachments.upload(files);
          }}
          onChange={(event) => {
            setDraft(event.target.value);
            completion.selection(event.currentTarget);
            completion.reset();
            setSelected(0);
            setDismissed(false);
          }}
          onCompositionStart={() => {
            composing.current = true;
            completion.setComposing(true);
          }}
          onCompositionEnd={(event) => {
            composing.current = false;
            completion.setComposing(false);
            completion.selection(event.currentTarget);
          }}
          onKeyDown={(event) => {
            // WebKit can end composition before the candidate-confirming Enter.
            // That key still carries the IME marker even when isComposing is false.
            if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229 || composing.current) return;
            if (completion.onKey(event)) return;
            if (available.length && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
              event.preventDefault();
              setSelected((n) => (n + (event.key === 'ArrowDown' ? 1 : -1) + available.length) % available.length);
            } else if (event.key === 'Escape') {
              if (reconnectingMessage) {
                cancelMessage();
              }
              setDismissed(true);
              setError(null);
            } else if (event.key === 'Enter' && !event.shiftKey) {
              event.preventDefault();
              if (event.repeat) return;
              const operation = available[selected] ? command(available[selected].name) : submit();
              void operation.catch(() => {});
            }
          }}
        />
        <div className="composer-tools">
          <div className="composer-options">
            <IconButton label={t('Session status (/status)')} onClick={onStatus}>
              <Activity size={16} />
            </IconButton>

            <SettingsMenu
              chat={chat}
              disabled={settingDisabled}
              menu={menu}
              setMenu={setMenu}
              setMode={setMode}
              perform={perform}
            />
          </div>
          <div className="composer-send-controls">
            {(chat.turn || reconnectingMessage) && (
              <IconButton
                className={!hasMessage ? 'send' : ''}
                label={reconnectingMessage ? t('Cancel message') : t('Stop task')}
                disabled={busy && !reconnectingMessage}
                onClick={() => {
                  if (reconnectingMessage) {
                    cancelMessage();
                  } else {
                    void perform({ action: 'interrupt', turn: chat.turn! }).catch(() => {});
                  }
                }}
              >
                <Square size={13} fill="currentColor" />
              </IconButton>
            )}
            {(!chat.turn || hasMessage) && (
              <IconButton
                className="send"
                label={
                  chat.turn
                    ? t('Send follow-up')
                    : revisingPlan
                      ? t('Send plan changes')
                      : newGoal
                        ? t('Start goal')
                        : t('Send message')
                }
                disabled={
                  busy || preparing || attachments.pending || !hasMessage || (!canSend && !commandInput(chat.draft))
                }
                onClick={() => {
                  void submit().catch(() => {});
                }}
              >
                <ArrowUp size={17} />
              </IconButton>
            )}
          </div>
        </div>
      </div>
      {details}
      <ErrorText message={attachments.error || completion.error || errorMessage || error} />
    </div>
  );
}
