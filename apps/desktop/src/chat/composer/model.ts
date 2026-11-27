import type { ComposerMode, SessionAction } from '../../bridge/session';
import type { Goal, Model, Settings } from '../../bridge/types';

/** Presentation state shared by a local draft and an acknowledged native session. */
export interface ComposerState {
  server: string;
  draft: string;
  composerMode: ComposerMode;
  goal: Goal | null;
  turn: string | null;
  ready: boolean;
  canReconnect?: boolean;
  models: Model[];
  settingsState?: 'loading' | 'error' | 'ready';
  settings: Pick<Settings, 'service_tier' | 'summary' | 'plan_effort'> & {
    mode: 'agent' | 'plan';
    model: string | null;
    effort: string | null;
    full_access: boolean | null;
    approval_policy: string | null;
    reviewer: string | null;
  };
}
export type RequestedSettings = Extract<SessionAction, { action: 'settings' }>['settings'];
