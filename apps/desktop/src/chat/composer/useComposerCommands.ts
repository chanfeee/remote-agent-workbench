import { useState, type Dispatch, type RefObject, type SetStateAction } from 'react';
import { failure } from '../../bridge/client';
import type { ComposerMode, ComposerReference, SessionAction } from '../../bridge/session';
import { useI18n } from '../../i18n';
import type { SlashCommand, SlashCommandHandler } from '../commands';
import {
  builtInCommands,
  commandInput,
  fastServiceTier,
  nonFastServiceTier,
  suggestions,
  unavailableCommand,
} from '../commands';
import type { ComposerState } from './model';
import type { useFileCompletion } from './useFileCompletion';
import type { useCustomPrompts } from './customPrompts';
import type { SettingsMenuName } from './SettingsMenu';

type Execute = (run: () => Promise<void>, kind?: 'action' | 'recoveryMessage') => Promise<void>;
type Completion = ReturnType<typeof useFileCompletion>;
type CustomPrompts = ReturnType<typeof useCustomPrompts>;
type IdeContext = { available: boolean; enabled: boolean; toggle: () => void; annotate: (text: string) => string };

export function useComposerCommands({
  chat,
  contextualCommands,
  customPrompts,
  completion,
  input,
  setDraft,
  onAction,
  onStatus,
  onCommand,
  setMenu,
  setFeedbackOpen,
  onMemories,
  memoriesAvailable,
  setError,
  execute,
  perform,
  setMode,
  settingDisabled,
  canSend,
  ready,
  busy,
  preparing,
  ownsSubmissionDraft,
  references,
  setReferences,
  ide,
}: {
  chat: ComposerState;
  contextualCommands: readonly SlashCommand[];
  customPrompts: CustomPrompts;
  completion: Completion;
  input: RefObject<HTMLTextAreaElement | null>;
  setDraft: (text: string, expected?: string) => void;
  onAction: (action: SessionAction) => Promise<void>;
  onStatus: () => void;
  onCommand?: SlashCommandHandler;
  setMenu: (menu: SettingsMenuName | null) => void;
  setFeedbackOpen: (open: boolean) => void;
  onMemories: (open: boolean) => void;
  memoriesAvailable: boolean;
  setError: Dispatch<SetStateAction<string | null>>;
  execute: Execute;
  perform: (action: SessionAction) => Promise<void>;
  setMode: (mode: ComposerMode) => Promise<void>;
  settingDisabled: boolean;
  canSend: boolean;
  ready: boolean;
  busy: boolean;
  preparing: boolean;
  ownsSubmissionDraft: boolean;
  references: ComposerReference[];
  setReferences?: (references: ComposerReference[]) => void;
  ide?: IdeContext;
}) {
  const { t } = useI18n();
  const [dismissed, setDismissed] = useState(false);
  const model = chat.models.find((item) => item.id === chat.settings.model);
  const fastTier = fastServiceTier(model);
  const fastEnabled = Boolean(fastTier && (chat.settings.service_tier ?? model?.default_service_tier) === fastTier.id);
  const local = new Set(['status', 'plan', 'goal', 'model', 'reasoning', 'permissions', 'feedback', 'init', 'mention']);
  if (fastTier) local.add('fast');
  if (ide?.available || ide?.enabled) local.add('ide-context');
  if (memoriesAvailable) local.add('memories');
  const commandOptions: SlashCommand[] = [
    ...builtInCommands
      .filter((command) => local.has(command.name))
      .map((command) =>
        command.name === 'ide-context'
          ? {
              ...command,
              description: ide?.enabled
                ? 'Stop sharing the active RAW editor selection'
                : 'Share the active RAW editor selection',
            }
          : command,
      ),
    ...contextualCommands,
    ...completion.referenceCommands,
    ...customPrompts.commands,
  ].filter((command, index, all) => all.findIndex((item) => item.name === command.name) === index);
  const available = dismissed ? [] : suggestions(chat.draft, commandOptions);

  const focusInputAtEnd = (value: string, openFilePicker = false) => {
    requestAnimationFrame(() => {
      if (!input.current || input.current.value !== value) return;
      input.current.focus();
      input.current.setSelectionRange(value.length, value.length);
      if (openFilePicker) completion.selection(input.current);
    });
  };
  const sendCommandMessage = async (text: string) => {
    if (!canSend) {
      setError(t('Wait for the current operation before sending a message.'));
      return;
    }
    await execute(
      async () => {
        const annotated = ide?.annotate(text) ?? text;
        const messageReferences = references.length ? { references: structuredClone(references) } : {};
        await onAction(
          chat.turn
            ? { action: 'steer', turn: chat.turn, text: annotated, ...messageReferences }
            : { action: 'submit', text: annotated, ...messageReferences },
        );
        if (!ownsSubmissionDraft) {
          setDraft('', chat.draft);
          setReferences?.([]);
        }
        input.current?.focus();
      },
      !ready && !chat.turn && !ownsSubmissionDraft ? 'recoveryMessage' : 'action',
    );
  };
  const run = async (name: string, argument = '', fromMenu = false) => {
    let preserveDraft = false;
    const definition = commandOptions.find((item) => item.name === name);
    if (!definition && !name.startsWith('prompts:')) {
      setError(t('The /{command} command is unavailable in this chat.', { command: name }));
      return;
    }
    if (definition?.insertText !== undefined) {
      const value = definition.insertText;
      if (definition.reference && setReferences) {
        const identity = (reference: ComposerReference) =>
          `${reference.kind}\u0000${reference.name}\u0000${reference.path}`;
        const next = references.some((reference) => identity(reference) === identity(definition.reference!))
          ? references
          : [...references, definition.reference];
        setReferences(next);
      }
      setDraft(value, chat.draft);
      setDismissed(true);
      focusInputAtEnd(value, value.startsWith('@'));
      return;
    }
    if (name.startsWith('prompts:')) {
      if (fromMenu) {
        const value = `/${name} `;
        setDraft(value, chat.draft);
        setDismissed(true);
        focusInputAtEnd(value);
        return;
      }
      try {
        await sendCommandMessage(await customPrompts.expand(name, argument));
        setDismissed(true);
      } catch (error) {
        setError(failure(error).message);
      }
      return;
    }
    if (['plan', 'goal', 'model', 'reasoning', 'permissions', 'fast'].includes(name) && settingDisabled) {
      setError(t('Wait for the current operation before changing session settings.'));
      return;
    }
    if (
      ['compact', 'review'].includes(name) &&
      (busy || preparing || Boolean(chat.turn) || !ready || chat.goal?.status === 'active')
    ) {
      setError(t('Stop the current task and pause its goal before compacting or reviewing this chat.'));
      return;
    }
    if (name === 'status') onStatus();
    else if (name === 'plan') await setMode(chat.composerMode === 'plan' ? 'code' : 'plan');
    else if (name === 'goal') await setMode('goal');
    else if (name === 'fast' && fastTier) {
      const nextTier = fastEnabled ? nonFastServiceTier(model, fastTier) : fastTier.id;
      if (nextTier === undefined) setError(t('This model only offers the Fast service tier.'));
      else await perform({ action: 'settings', settings: { service_tier: nextTier } });
    } else if (name === 'compact') await perform({ action: 'compact' });
    else if (name === 'review')
      await perform({
        action: 'review',
        target: argument ? { type: 'base_branch', branch: argument } : { type: 'uncommitted_changes' },
      });
    else if (name === 'model' || name === 'reasoning') setMenu('model');
    else if (name === 'permissions') setMenu('permissions');
    else if (name === 'feedback') setFeedbackOpen(true);
    else if (name === 'memories') onMemories(true);
    else if (name === 'init')
      await sendCommandMessage(
        'Inspect this project and any existing AGENTS.md files first. If an AGENTS.md already exists, do not overwrite it; suggest a small update instead. Otherwise create a concise AGENTS.md scaffold tailored to this repository, using only build, test, and coding conventions that you can verify from its files.',
      );
    else if (name === 'mention') {
      setDraft('@', chat.draft);
      completion.reset();
      focusInputAtEnd('@', true);
    } else if (name === 'ide-context' && ide) ide.toggle();
    else if (onCommand) {
      await execute(async () => {
        const replacement = await onCommand(name, argument);
        preserveDraft = typeof replacement === 'string';
        setDraft(typeof replacement === 'string' ? replacement : '', chat.draft);
      });
    }
    if (name === 'goal') setDraft(argument, chat.draft);
    else if (name !== 'mention' && name !== 'ide-context' && !name.startsWith('prompts:') && !preserveDraft)
      setDraft('', chat.draft);
    setDismissed(true);
  };
  const parse = (text: string) => commandInput(text, commandOptions) ?? unavailableCommand(text, commandOptions);
  return {
    available,
    commandOptions,
    run,
    parse,
    dismiss: () => setDismissed(true),
    reset: () => setDismissed(false),
    annotate: (text: string) => ide?.annotate(text) ?? text,
    objectiveWithReferences: (text: string) =>
      references.length
        ? `${text}\n\nSelected references:\n${references
            .map((reference) => {
              const label = reference.name.replace(/[\\[\]]/gu, '\\$&');
              const path = reference.path.replace(/[<>\s]/gu, encodeURIComponent);
              return `- [${label}](<${path}>)`;
            })
            .join('\n')}`
        : text,
  };
}
