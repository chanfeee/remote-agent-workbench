import { translate, useI18n } from '../i18n';
import type { RateLimit, RateWindow } from '../bridge/session';
import { fullTime } from '../chat/time';
import { remaining, windowLabel } from './format';
export function Limits({
  limits,
  updatedAt,
  error,
  loading,
  unavailable = 'Usage limits are unavailable for this account or provider.',
}: {
  limits: RateLimit[];
  updatedAt: number | null;
  error: string | null;
  loading: boolean;
  unavailable?: string;
}) {
  const { locale, t } = useI18n();
  const window = (value: RateWindow | null, fallback: string) =>
    value && (
      <div className="limit-window">
        <div>
          <span>{windowLabel(value, fallback)}</span>
          <strong>{t('{percent}% left', { percent: remaining(value) })}</strong>
        </div>
        <progress
          aria-label={t('{label} remaining', { label: windowLabel(value, fallback) })}
          max={100}
          value={remaining(value)}
        />
        {value.resets_at != null && <small>{t('Resets {time}', { time: fullTime(value.resets_at) })}</small>}
      </div>
    );
  return (
    <div className="usage-limits">
      {limits.map((limit, index) => (
        <div className="usage-limit" key={limit.id ?? `${limit.name}-${index}`}>
          {limits.length > 1 && <strong>{limit.name}</strong>}
          {window(limit.primary, t('Primary limit'))}
          {window(limit.secondary, t('Secondary limit'))}
          {!limit.primary && !limit.secondary && <p className="muted">{t('No usage windows reported.')}</p>}
        </div>
      ))}
      {!limits.length && (
        <p className="muted">{loading ? t('Checking usage limits…') : translate(locale, unavailable)}</p>
      )}
      {updatedAt != null && (
        <small>
          {error ? t('Last available') : t('Updated')} {fullTime(updatedAt)}
        </small>
      )}
      {error && (
        <p className="usage-error">
          {t('Could not refresh usage.')} {translate(locale, error)}
        </p>
      )}
    </div>
  );
}
