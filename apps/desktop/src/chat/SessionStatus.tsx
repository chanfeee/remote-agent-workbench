import { translate, useI18n, type Message } from '../i18n';
import { Copy, RotateCw } from 'lucide-react';
import type { ChatState, ChatUpdate } from './state';

import { IconButton, Modal } from '../ui/controls';
import { Limits } from '../usage/Limits';
import { useSessionUsage } from '../usage/session';
import { goalLabels, goalTokenUsage } from './composer/GoalProgress';
import { permissionLabel } from './permissions';
import { duration } from './time';
export function SessionStatus({
  chat,
  update,
  onClose,
  report,
}: {
  chat: ChatState;
  update: ChatUpdate;
  onClose: () => void;
  report: (error: unknown) => void;
}) {
  const { locale, t } = useI18n();
  const { loading, refresh } = useSessionUsage(chat, update, true);
  const { status } = chat;
  const usage = status.usage;
  const activity = chat.closed
    ? 'Closed'
    : chat.questions.length
      ? 'Waiting for your input'
      : chat.turn
        ? 'Working'
        : ({ idle: 'Idle', active: 'Working', notLoaded: 'Not loaded', systemError: 'Error' }[status.activity] ??
          status.activity);
  const environment = {
    ready: 'Ready',
    reconnecting: 'Reconnecting',
    recovering: 'Recovering',
    disconnected: 'Manually disconnected',
    action_required: 'Needs attention',
    closed: 'Closed',
  }[chat.environment.status];
  const row = (name: Message | 'Codex', value: React.ReactNode) => (
    <div className="status-row">
      <dt>{name === 'Codex' ? name : t(name)}</dt>
      <dd>{value}</dd>
    </div>
  );
  return (
    <Modal
      closeLabel={t('Close')}
      title={t('Session status')}
      onClose={onClose}
      description={t('Current settings, context and usage for this conversation.')}
    >
      <div className="session-status">
        <dl>
          {row(
            'Session',
            <span className="status-id">
              <code>{chat.session.id}</code>
              <IconButton
                label={t('Copy session ID')}
                onClick={() => {
                  void navigator.clipboard.writeText(chat.session.id).catch(report);
                }}
              >
                <Copy size={13} />
              </IconButton>
            </span>,
          )}
          {row('Workspace', `${chat.server} · ${chat.session.cwd}`)}
          {row(
            'Model',
            `${chat.settings.model}${chat.settings.effort ? ` · ${translate(locale, chat.settings.effort)}` : ''}`,
          )}
          {row('Provider', status.provider ?? t('Unavailable'))}
          {row('Mode', t(chat.composerMode === 'goal' ? 'Goal' : chat.settings.mode === 'plan' ? 'Plan' : 'Code'))}
          {row('Permissions', t(permissionLabel(chat.settings)))}
          {row(
            'Approval policy',
            t(
              (
                {
                  'on-request': 'On request',
                  never: 'Never',
                  'on-failure': 'On failure',
                  untrusted: 'Untrusted commands',
                } as Partial<Record<string, Message>>
              )[chat.settings.approval_policy] ?? 'Custom',
            ),
          )}
          {row('Codex', translate(locale, activity))}
          {status.active_flags.length > 0 &&
            row('Activity', status.active_flags.map((v) => translate(locale, v.replace(/([A-Z])/g, ' $1'))).join(', '))}
          {row('Execution environment', translate(locale, environment))}
        </dl>
        <div className="status-section">
          <h3>{t('Context')}</h3>
          {usage ? (
            <>
              <dl>
                {row('Latest turn', t('{count} tokens', { count: usage.last_tokens.toLocaleString() }))}
                {row(
                  'Context window',
                  usage.context_window == null
                    ? t('Unavailable')
                    : t('{count} tokens', { count: usage.context_window.toLocaleString() }),
                )}
                {row(
                  'Input / cached',
                  `${usage.input_tokens.toLocaleString()} / ${usage.cached_input_tokens.toLocaleString()}`,
                )}
                {row(
                  'Output / reasoning',
                  `${usage.output_tokens.toLocaleString()} / ${usage.reasoning_tokens.toLocaleString()}`,
                )}
                {row('Session total', t('{count} tokens', { count: usage.total_tokens.toLocaleString() }))}
              </dl>
              <small>{t('Latest turn usage is separate from the session’s cumulative total.')}</small>
            </>
          ) : (
            <p className="muted">{t('Context usage is unavailable until Codex reports it.')}</p>
          )}
        </div>
        <div className="status-section">
          <div className="status-heading">
            <h3>{t('Usage limits')}</h3>
            <IconButton
              label={t('Refresh session status')}
              disabled={loading || chat.closed}
              onClick={() => void refresh(true)}
            >
              <RotateCw size={13} className={loading ? 'spinning' : ''} />
            </IconButton>
          </div>
          <Limits
            limits={status.limits}
            updatedAt={status.limits_updated_at}
            error={status.limits_error}
            loading={loading}
          />
        </div>
        {chat.goal && (
          <div className="status-section">
            <h3>
              {t('Goal')} · {t(goalLabels[chat.goal.status])}
            </h3>
            <p>{chat.goal.objective}</p>
            <small>
              {duration(chat.goal.time_used_seconds)} · {goalTokenUsage(chat.goal)}
            </small>
          </div>
        )}
        {chat.closed && (
          <p className="muted">{t('This session is closed. Values reflect its last available state.')}</p>
        )}
      </div>
    </Modal>
  );
}
