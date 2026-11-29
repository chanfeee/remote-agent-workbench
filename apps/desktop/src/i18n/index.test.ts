import { describe, expect, it } from 'vitest';
import type { AppLanguage } from '../bridge/preferences';
import { resolveLocale, translate } from '.';
import { catalogs, zh } from './zh';

describe('locale resolution', () => {
  it.each<[AppLanguage, string, string]>([
    ['system', 'en-US', 'en'],
    ['system', 'fr-FR', 'en'],
    ['system', 'zh-CN', 'zh-CN'],
    ['system', 'ZH-hant-TW', 'zh-CN'],
    ['system', '', 'en'],
    ['en', 'zh-CN', 'en'],
    ['zh-CN', 'en-US', 'zh-CN'],
  ])('resolves %s with browser language %s to %s', (language, browser, locale) => {
    expect(resolveLocale(language, browser)).toBe(locale);
  });
});

it('interpolates values in both locales and preserves unknown keys', () => {
  expect(translate('en', 'Show {count} active operations', { count: 3 })).toBe('Show 3 active operations');
  expect(translate('zh-CN', 'Show {count} active operations', { count: 0 })).toBe('查看 0 项正在进行的操作');
  expect(translate('zh-CN', 'Missing message for {name}', { name: '$& {count}' })).toBe(
    'Missing message for $& {count}',
  );
  expect(translate('zh-CN', 'Unknown message')).toBe('Unknown message');
  expect(translate('zh-CN', 'toString')).toBe('toString');
});

it('keeps domain keys unique and preserves English placeholders in Chinese', () => {
  const placeholders = (value: string) =>
    [...new Set(Array.from(value.matchAll(/\{(\w+)\}/g), ([, name]) => name))].sort();
  const entries = Object.values(catalogs).flatMap((catalog) => Object.entries(catalog));
  expect(Object.keys(zh)).toHaveLength(entries.length);
  for (const [english, chinese] of entries) {
    expect(chinese.trim(), english).not.toBe('');
    expect(placeholders(chinese), english).toEqual(placeholders(english));
  }
});
