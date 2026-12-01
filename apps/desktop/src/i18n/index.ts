import { useSyncExternalStore } from 'react';
import type { AppLanguage } from '../bridge/preferences';
import { getAppPreferences, subscribeAppPreferences } from '../settings/preferences';
import { zh, type Message } from './zh';

export type { Message } from './zh';
export type Locale = 'en' | 'zh-CN';
type Variables = Readonly<Record<string, string | number>>;
export type LocalizableText = string | { key: Message; vars: Variables };

export function resolveLocale(language: AppLanguage, navigatorLanguage: string): Locale {
  return language === 'zh-CN' || (language === 'system' && /^zh/i.test(navigatorLanguage)) ? 'zh-CN' : 'en';
}

export function currentLocale(): Locale {
  return resolveLocale(getAppPreferences().language, globalThis.navigator?.language ?? 'en');
}

function subscribe(listener: () => void) {
  const unsubscribe = subscribeAppPreferences(listener);
  globalThis.window?.addEventListener('languagechange', listener);
  return () => {
    unsubscribe();
    globalThis.window?.removeEventListener('languagechange', listener);
  };
}

if (typeof document !== 'undefined') {
  const syncDocumentLanguage = () => {
    document.documentElement.lang = currentLocale();
  };
  syncDocumentLanguage();
  const unsubscribe = subscribe(syncDocumentLanguage);
  import.meta.hot?.dispose(unsubscribe);
}

// English messages double as keys so defaults and accessible names stay verbatim.
export function translate(locale: Locale, key: string, vars?: Variables): string {
  const executionOnOtherNode =
    'The execution belongs to a different cluster node. Check Jobs. Retry uses the configured SSH alias to reconnect to the original execution.';
  const replayExpired =
    'The execution is still running, but earlier events are no longer available. Check Jobs and its output before reopening the conversation. Retry checks the original execution.';
  if (locale === 'zh-CN' && [executionOnOtherNode, replayExpired].some((prefix) => key.startsWith(`${prefix}\n`))) {
    return key
      .split('\n')
      .map((line, index) => {
        if (index === 0) return translateKey(locale, line);
        const node = /^(Original node|Connected node): ([^\r\n]*)$/.exec(line);
        if (node) return translateKey(locale, `${node[1]}: {node}`, { node: node[2] });
        const check = /^Connection check: ([^\r\n]*)$/.exec(line);
        if (check) return translateKey(locale, 'Connection check: {detail}', { detail: check[1] });
        return translateKey(locale, line);
      })
      .join('\n');
  }
  return translateKey(locale, key, vars);
}

function translateKey(locale: Locale, key: string, vars?: Variables): string {
  const template = locale === 'zh-CN' && Object.hasOwn(zh, key) ? zh[key as Message] : key;
  return vars
    ? template.replace(/\{(\w+)\}/g, (token, name: string) => (Object.hasOwn(vars, name) ? String(vars[name]) : token))
    : template;
}

export function displayText(locale: Locale, text: LocalizableText): string {
  return typeof text === 'string' ? translate(locale, text) : translate(locale, text.key, text.vars);
}

export function t(key: Message, vars?: Variables): string {
  return translate(currentLocale(), key, vars);
}

export function useI18n() {
  const locale = useSyncExternalStore(subscribe, currentLocale, currentLocale);
  return { locale, t: (key: Message, vars?: Variables) => translate(locale, key, vars) };
}
