import type { LocalizableText } from '../i18n';
import { emptyStatus, type ComposerMode, type SessionStatus, type TurnState } from '../bridge/session';
import { reduceBatch } from './batch';
export { reduceBatch, reduceEvent } from './batch';
import type {
  AsyncQuestion,
  Environment,
  Goal,
  Interaction,
  Model,
  Plan,
  Session,
  SessionSnapshot,
  Settings,
  ToolItem,
} from '../bridge/types';
export interface Message {
  id: string;
  clientId?: string;
  role: 'user' | 'assistant';
  delivery?: string;
  questions?: AsyncQuestion[];
  turn?: string;
  text: string;
  sentAt?: number;
  phase?: string;
  tool?: ToolItem;
  plan?: boolean;
  complete?: boolean;
  canEdit?: boolean;
}
export type ChatUpdate = (change: Partial<ChatState> | ((chat: ChatState) => ChatState)) => void;
export interface Question {
  id: string;
  description?: string;
  interaction?: Interaction;
  threadId?: string | null;
  subagent?: boolean;
}
export interface MessageEdit {
  id: string;
  clientId: string;
  turn: string;
  text: string;
  removedTurns: string[];
  reverted?: boolean;
  uncertain?: boolean;
  busy?: boolean;
  error?: string;
}
export interface ChatState {
  draftReferences?: import('../bridge/session').ComposerReference[];
  goal: Goal | null;
  plan: Plan | null;
  session: Session;
  server: string;
  settings: Settings;
  models: Model[];
  messages: Message[];
  questions: Question[];
  turn: string | null;
  turns: Record<string, TurnState>;
  status: SessionStatus;
  composerMode: ComposerMode;
  environment: Environment;
  draft: string;
  edit?: MessageEdit;
  scroll: number | null;
  closed: boolean;
  warning: LocalizableText | null;
  nextCursor: string | null;
  // Native ownership can be established before the first history read succeeds.
  historyReady: boolean;
  historyLoading: boolean;
  historyError: { message: string; cursor: string | null } | null;
  discardedTurns: string[];
}
export function initialChat(session: Session, server: string, settings: Settings, models: Model[]): ChatState {
  return {
    goal: null,
    plan: null,
    session,
    server,
    settings,
    models,
    messages: [],
    questions: [],
    turn: null,
    turns: {},
    status: emptyStatus(),
    composerMode: settings.mode === 'plan' ? 'plan' : 'code',
    environment: { status: 'ready' },
    draft: '',
    scroll: null,
    closed: false,
    warning: null,
    nextCursor: null,
    historyReady: true,
    historyLoading: false,
    historyError: null,
    discardedTurns: [],
  };
}
export function applySnapshot(
  chat: ChatState,
  snapshot: SessionSnapshot,
  usageAtRequest = chat.status.usage,
): ChatState {
  const discarded = !!snapshot.current_turn && chat.discardedTurns.includes(snapshot.current_turn.id);
  const current = discarded ? null : snapshot.current_turn;
  return reduceBatch(
    {
      ...chat,
      goal: snapshot.goal,
      plan: snapshot.plan && !chat.discardedTurns.includes(snapshot.plan.turn) ? snapshot.plan : null,
      settings: snapshot.settings,
      environment: snapshot.environment,
      status: {
        ...snapshot.status,
        usage: discarded
          ? null
          : chat.status.usage !== usageAtRequest
            ? chat.status.usage
            : (snapshot.status.usage ?? chat.status.usage),
      },
      turn: snapshot.turn && !chat.discardedTurns.includes(snapshot.turn) ? snapshot.turn : null,
      turns: current ? { ...chat.turns, [current.id]: current } : chat.turns,
      closed: snapshot.closed,
      questions: [],
    },
    snapshot.pending,
  );
}
