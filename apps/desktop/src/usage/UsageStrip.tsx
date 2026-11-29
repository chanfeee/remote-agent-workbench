import { useI18n } from '../i18n';
import type { ChatState, ChatUpdate } from '../chat/state';
import { fullTime } from '../chat/time';
import { useAppPreferences } from '../settings/preferences';
import { compactTokens, contextPercent, quotaWindow, remaining } from './format';
import { useNativeUsage } from './native';
import { useSessionUsage } from './session';

export function UsageStrip({
  chat,
  update,
  onDetails,
}: {
  chat?: ChatState;
  update?: ChatUpdate;
  onDetails: () => void;
}) {
  const { t } = useI18n();
  const prefs = useAppPreferences();
  const native = useNativeUsage(false);
  useSessionUsage(chat, update, prefs.five_hour_limit || prefs.weekly_limit);
  const limits = chat ? chat.status.limits : (native.value?.limits ?? []);
  const error = chat ? chat.status.limits_error : native.error;
  const at = chat ? chat.status.limits_updated_at : native.updatedAt;
  const stale = Boolean(error || chat?.closed || (at && Date.now() / 1000 - at > 120));
  const usage = chat?.status.usage ?? null;
  const context = contextPercent(usage);
  const quota = (label: string, minutes: number) => {
    const window = quotaWindow(limits, minutes);
    return {
      key: minutes,
      label: `${label} ${window ? t('{percent}% left', { percent: remaining(window) }) : '—'}${window && stale ? t(' · Cached') : ''}`,
      title: window
        ? (window.resets_at == null
            ? t('Reset time unavailable.')
            : t('Resets {time}.', { time: fullTime(window.resets_at) })) +
          (at ? t(' Updated {time}.', { time: fullTime(at) }) : '')
        : t('Usage is unavailable. Open details for account information.'),
    };
  };
  const items = [
    ...(prefs.five_hour_limit ? [quota(t('5h'), 300)] : []),
    ...(prefs.weekly_limit ? [quota(t('Weekly'), 10080)] : []),
    ...(prefs.context_usage
      ? [
          {
            key: 'context',
            label: t('Context {value}', { value: context == null ? '—' : `${context}%` }),
            title: usage
              ? t('{used} / {total} tokens. Based on the latest native usage report.', {
                  used: usage.last_tokens.toLocaleString(),
                  total: usage.context_window?.toLocaleString() ?? t('unknown'),
                })
              : t('Context usage is available after Codex reports it.'),
          },
        ]
      : []),
    ...(prefs.session_tokens
      ? [
          {
            key: 'tokens',
            label: t('Tokens {count}', { count: usage ? compactTokens(usage.total_tokens) : '—' }),
            title: usage
              ? t('{count} total session tokens.', { count: usage.total_tokens.toLocaleString() })
              : t('Total tokens are available after Codex reports them.'),
          },
        ]
      : []),
  ];
  if (!items.length) return null;
  return (
    <div className="usage-strip" aria-label={t('Conversation usage')}>
      {items.map((item) => (
        <button key={item.key} onClick={onDetails} title={item.title}>
          {item.label}
        </button>
      ))}
    </div>
  );
}
