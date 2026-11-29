import { currentLocale, t } from '../i18n';

export function duration(seconds: number): string {
  if (seconds > 0 && seconds < 1) return t('<1s');
  const value = Math.max(0, Math.floor(seconds));
  const hours = Math.floor(value / 3600);
  const minutes = Math.floor((value % 3600) / 60);
  const remainder = value % 60;
  return hours
    ? t('{hours}h {minutes}m', { hours, minutes })
    : minutes
      ? t('{minutes}m {seconds}s', { minutes, seconds: remainder })
      : t('{count}s', { count: remainder });
}
export function clockTime(seconds: number): string {
  return new Date(seconds * 1000).toLocaleTimeString(currentLocale(), {
    hour: '2-digit',
    minute: '2-digit',
    hour12: false,
  });
}
export function fullTime(seconds: number): string {
  return new Date(seconds * 1000).toLocaleString(currentLocale(), { dateStyle: 'medium', timeStyle: 'long' });
}
