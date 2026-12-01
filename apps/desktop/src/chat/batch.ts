import { emptyTiming } from '../bridge/session';
import type { ComposerMode } from '../bridge/session';
import type { SessionEvent } from '../bridge/types';
import type { ChatState, Message, Question } from './state';
import { isRunningMcpTool, mergeTool, updateMcpProgress } from './toolState';

export function composerModeAfterSettings(mode: 'agent' | 'plan', current: ComposerMode): ComposerMode {
  if (mode === 'plan') return 'plan';
  return current === 'plan' ? 'code' : current;
}

export function reduceEvent(state: ChatState, event: SessionEvent): ChatState {
  return reduceBatch(state, [event]);
}

export function reduceBatch(state: ChatState, events: readonly SessionEvent[]): ChatState {
  let next = state;
  let messages: BatchMessages | undefined;
  for (const event of events) {
    const turn =
      'turn_id' in event
        ? event.turn_id
        : event.type === 'plan_changed'
          ? event.plan.turn
          : event.type === 'turn_started' || event.type === 'turn_completed'
            ? event.id
            : undefined;
    if (turn && next.discardedTurns.includes(turn)) continue;
    switch (event.type) {
      case 'user_message':
      case 'message':
      case 'plan_message':
      case 'tool_changed':
      case 'tool_output':
        messages ??= new BatchMessages(state.messages);
        messages.receive(next, event);
        if (event.type === 'tool_changed' && event.turn_id === next.turn && !isRunningMcpTool(event.item)) {
          const mcpProgress = updateMcpProgress(next.mcpProgress, event.item.id, '');
          if (mcpProgress !== next.mcpProgress) next = { ...next, mcpProgress };
        }
        break;
      case 'mcp_tool_progress': {
        if (event.thread_id !== next.session.id || event.turn_id !== next.turn || next.environment.status !== 'ready') {
          break;
        }
        const message = messages
          ? messages.item(event.item_id)
          : state.messages.find((item) => item.id === event.item_id);
        if (!message || message.turn !== event.turn_id || !isRunningMcpTool(message.tool)) break;
        const mcpProgress = updateMcpProgress(next.mcpProgress, event.item_id, event.message);
        if (mcpProgress !== next.mcpProgress) next = { ...next, mcpProgress };
        break;
      }
      default:
        next = reduceControl(next, event);
    }
  }
  return messages ? { ...next, messages: messages.finish() } : next;
}

type MessageEvent = Extract<
  SessionEvent,
  { type: 'user_message' | 'message' | 'plan_message' | 'tool_changed' | 'tool_output' }
>;
interface Edit {
  message: Message;
  text?: string[];
  output?: string[];
}

class BatchMessages {
  private messages: (Message | undefined)[];
  private hasDuplicate = false;
  private indexes?: Map<string, number>;
  private edits = new Map<number, Edit>();
  private userTurns = new Set<string>();

  constructor(initial: Message[]) {
    this.messages = initial.slice();
  }

  item(id: string): Message | undefined {
    if (!this.indexes) {
      const tail = this.messages[this.messages.length - 1];
      if (tail?.id === id) return tail;
    }
    const index = (this.indexes ??= this.indexMessages()).get(`item:${id}`);
    return index === undefined ? undefined : this.messages[index];
  }

  private edit(event: MessageEvent): Edit {
    const id = event.type === 'tool_changed' ? event.item.id : event.item_id;
    const tailIndex = this.messages.length - 1;
    const tail = this.messages[tailIndex];
    // Streaming updates to the tail assistant row leave IDs and user turns intact.
    if (!this.indexes && event.type !== 'user_message' && tail?.role === 'assistant' && tail.id === id) {
      return this.editAt(tailIndex, id);
    }

    const clientId = event.type === 'user_message' ? event.client_id : undefined;
    const indexes = (this.indexes ??= this.indexMessages());
    const key = `item:${id}`;
    const byId = indexes.get(key);
    const byClient = clientId ? indexes.get(`client:${clientId}`) : undefined;
    const index = Math.min(byId ?? this.messages.length, byClient ?? this.messages.length);
    const edit = this.editAt(index, id);
    if (byId !== undefined && byClient !== undefined && byId !== byClient) {
      const duplicate = Math.max(byId, byClient);
      const alias = this.messages[duplicate]?.clientId;
      if (alias) indexes.delete(`client:${alias}`);
      indexes.delete(`item:${this.messages[duplicate]!.id}`);
      this.messages[duplicate] = undefined;
      this.hasDuplicate = true;
      this.edits.delete(duplicate);
    }
    if (edit.message.id !== id) indexes.delete(`item:${edit.message.id}`);
    indexes.set(key, index);
    if (clientId) indexes.set(`client:${clientId}`, index);
    edit.message.id = id;
    if (event.type === 'user_message' && edit.message.clientId && edit.message.clientId !== clientId)
      indexes.delete(`client:${edit.message.clientId}`);
    return edit;
  }

  private indexMessages(): Map<string, number> {
    const indexes = new Map<string, number>();
    this.messages.forEach((message, index) => {
      if (!message) return;
      indexes.set(`item:${message.id}`, index);
      if (message.clientId) indexes.set(`client:${message.clientId}`, index);
      if (message.role === 'user' && message.turn) this.userTurns.add(message.turn);
    });
    return indexes;
  }

  private editAt(index: number, id: string): Edit {
    const previous = this.edits.get(index);
    if (previous) return previous;
    const existing = this.messages[index];
    const edit: Edit = { message: existing ? { ...existing } : { id, role: 'assistant', text: '' } };
    this.edits.set(index, edit);
    this.messages[index] = edit.message;
    return edit;
  }

  receive(state: ChatState, event: MessageEvent) {
    const edit = this.edit(event);
    const message = edit.message;
    switch (event.type) {
      case 'user_message': {
        message.clientId = event.client_id ?? undefined;
        message.role = 'user';
        message.text = event.text;
        edit.text = undefined;
        message.turn = event.turn_id;
        if (!this.userTurns.has(event.turn_id)) {
          message.sentAt ??= state.turns[event.turn_id]?.timing.started_at ?? undefined;
        }
        this.userTurns.add(event.turn_id);
        break;
      }
      case 'message':
      case 'plan_message':
        message.role = 'assistant';
        message.turn = event.turn_id || message.turn || state.turn || undefined;
        message.phase = event.type === 'message' ? (event.phase ?? message.phase) : undefined;
        message.plan = event.type === 'plan_message';
        message.delivery = event.type === 'message' ? (event.delivery ?? message.delivery) : undefined;
        message.complete = event.complete;
        if (event.complete) {
          if (event.type === 'message') message.questions = event.questions;
          message.text = event.text;
          edit.text = undefined;
        } else {
          (edit.text ??= [message.text]).push(event.text);
        }
        break;
      case 'tool_changed':
        this.flushOutput(edit);
        message.role = 'assistant';
        message.text = '';
        edit.text = undefined;
        message.tool = mergeTool(message.tool, event.item);
        message.turn = event.turn_id || state.turn || undefined;
        break;
      case 'tool_output': {
        message.role = 'assistant';
        message.text = '';
        edit.text = undefined;
        message.turn = event.turn_id || state.turn || undefined;
        message.tool ??= {
          id: event.item_id,
          kind: 'commandExecution',
          title: 'Command',
          status: 'inProgress',
          output: '',
          changes: [],
        };
        // History can restore a finished tool while its earlier deltas are still arriving.
        const source = message.tool.output_source;
        if (source?.turn === event.turn_id && source.item === event.item_id) break;
        (edit.output ??= [message.tool.output]).push(event.text);
        break;
      }
    }
  }

  finish(): Message[] {
    for (const edit of this.edits.values()) {
      if (edit.text) edit.message.text = edit.text.join('');
      this.flushOutput(edit);
    }
    if (this.hasDuplicate) {
      let length = 0;
      for (const message of this.messages) {
        if (message) this.messages[length++] = message;
      }
      this.messages.length = length;
    }
    return this.messages as Message[];
  }

  private flushOutput(edit: Edit) {
    if (!edit.output) return;
    edit.message.tool = { ...edit.message.tool!, output: edit.output.join('').slice(-262144) };
    edit.output = undefined;
  }
}

function reduceControl(state: ChatState, event: SessionEvent): ChatState {
  switch (event.type) {
    case 'session_updated':
      return { ...state, session: event.session };
    case 'activity_changed':
      return { ...state, status: { ...state.status, activity: event.activity, active_flags: event.active_flags } };
    case 'usage_changed':
      return { ...state, status: { ...state.status, usage: event.usage } };
    case 'rate_limits_changed':
      return {
        ...state,
        status: { ...state.status, limits: event.limits, limits_error: null, limits_updated_at: Date.now() / 1000 },
      };
    case 'goal_changed':
      return { ...state, goal: event.goal };
    case 'plan_changed':
      return { ...state, plan: event.plan };
    case 'approval_requested':
    case 'interaction_requested':
      return {
        ...state,
        questions: uniqueQuestion(state.questions, {
          id: event.request_id,
          threadId: event.thread_id,
          subagent: event.subagent,
          ...(event.type === 'approval_requested'
            ? { description: event.description }
            : { interaction: event.interaction }),
        }),
      };
    case 'interaction_required':
      return { ...state, warning: { key: 'Unsupported interaction: {kind}', vars: { kind: event.kind } } };
    case 'interaction_resolved':
      return { ...state, questions: state.questions.filter((q) => q.id !== event.request_id) };
    case 'turn_started':
      return {
        ...state,
        turn: event.id,
        mcpProgress: state.turn === event.id ? state.mcpProgress : new Map(),
        warning: null,
        plan: null,
        turns: { ...state.turns, [event.id]: { id: event.id, status: 'inProgress', timing: event.timing } },
      };
    case 'turn_completed': {
      const previous = state.turns[event.id]?.timing ?? emptyTiming();
      return {
        ...state,
        turn: state.turn === event.id ? null : state.turn,
        mcpProgress: state.turn === event.id ? new Map() : state.mcpProgress,
        turns: {
          ...state.turns,
          [event.id]: {
            id: event.id,
            status: event.outcome.status,
            timing: { ...event.timing, started_at: event.timing.started_at ?? previous.started_at },
          },
        },
        warning: event.outcome.status === 'failed' ? (event.outcome.message ?? 'Task failed.') : state.warning,
      };
    }
    case 'settings_changed':
      return {
        ...state,
        settings: event.settings,
        composerMode: composerModeAfterSettings(event.settings.mode, state.composerMode),
      };
    case 'environment_changed':
      return {
        ...state,
        environment: event.state,
        mcpProgress: event.state.status === 'ready' ? state.mcpProgress : new Map(),
      };
    case 'warning':
      return { ...state, warning: event.message };
    case 'closed':
      return {
        ...state,
        closed: true,
        turn: null,
        mcpProgress: new Map(),
        environment: { status: 'closed' },
        questions: [],
        warning: event.reason,
      };
    default:
      return state;
  }
}
function uniqueQuestion(questions: Question[], question: Question): Question[] {
  return [...questions.filter((q) => q.id !== question.id), question];
}
