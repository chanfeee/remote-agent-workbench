import { useI18n } from '../i18n';
import { Monitor, Moon, Sun } from 'lucide-react';
import { Switch } from 'radix-ui';
import type { AppLanguage, AppPreferences } from '../bridge/preferences';
import { changeAppPreferences, useAppPreferences } from './preferences';

const details = [
  ['five_hour_limit', '5-hour limit', 'Remaining allowance in your current 5-hour window.'],
  ['weekly_limit', 'Weekly limit', 'Remaining allowance in your weekly window.'],
  ['context_usage', 'Context usage', 'How much of this conversation’s context is in use.'],
  ['session_tokens', 'Session tokens', 'Total tokens reported for this conversation.'],
] as const;
const themes = { system: 'System', light: 'Light', dark: 'Dark' } as const;
const languages: AppLanguage[] = ['system', 'en', 'zh-CN'];

export function GeneralSettings({ report }: { report: (error: unknown) => void }) {
  const { t } = useI18n();
  const preferences = useAppPreferences();
  return (
    <div className="general-settings">
      <section className="settings-group">
        <h3>{t('Appearance')}</h3>
        <div className="setting-row">
          <div>
            <strong>{t('Theme')}</strong>
            <small>{t('Choose how RAW looks.')}</small>
          </div>
          <div className="theme-options" role="group" aria-label={t('Appearance')}>
            {(['system', 'light', 'dark'] as const).map((theme) => {
              const Icon = { system: Monitor, light: Sun, dark: Moon }[theme];
              return (
                <button
                  key={theme}
                  aria-pressed={preferences.theme === theme}
                  onClick={() => void changeAppPreferences({ theme }).catch(report)}
                >
                  <Icon size={14} />
                  {t(themes[theme])}
                </button>
              );
            })}
          </div>
        </div>
      </section>
      <section className="settings-group">
        <div className="setting-row">
          <div>
            <strong>{t('Language')}</strong>
            <small>{t('Choose the language used in RAW.')}</small>
          </div>
          <div className="theme-options" role="group" aria-label={t('Language')}>
            {languages.map((language) => (
              <button
                key={language}
                lang={language === 'system' ? undefined : language}
                aria-label={language === 'system' ? t('Match device language') : undefined}
                aria-pressed={preferences.language === language}
                onClick={() => void changeAppPreferences({ language }).catch(report)}
              >
                {language === 'system' ? t('System') : language === 'en' ? 'English' : '简体中文'}
              </button>
            ))}
          </div>
        </div>
      </section>
      <section className="settings-group">
        <h3>{t('Conversation details')}</h3>
        <p className="settings-caption">{t('Choose what appears below the message box.')}</p>
        {details.map(([key, label, description]) => (
          <div className="setting-row" key={key}>
            <label htmlFor={`setting-${key}`}>
              <strong>{t(label)}</strong>
              <small>{t(description)}</small>
            </label>
            <Switch.Root
              id={`setting-${key}`}
              className="setting-switch"
              checked={preferences[key]}
              onCheckedChange={(checked) =>
                void changeAppPreferences({ [key]: checked } as Partial<AppPreferences>).catch(report)
              }
            >
              <Switch.Thumb className="switch-thumb" />
            </Switch.Root>
          </div>
        ))}
      </section>
      <p className="settings-caption">{t('Applies to all windows. Changes are saved automatically.')}</p>
    </div>
  );
}
