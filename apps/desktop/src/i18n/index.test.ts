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

it('localizes cross-node recovery diagnostics and optional details', () => {
  const headline =
    'The execution belongs to a different cluster node. Check Jobs. Retry uses the configured SSH alias to reconnect to the original execution.';
  expect(translate('en', headline)).toBe(headline);
  expect(translate('zh-CN', headline)).toBe(
    '此执行属于集群中的另一节点。请查看「任务」。点击「重试」会使用已配置的 SSH 别名重新连接原执行。',
  );
  expect(
    translate(
      'zh-CN',
      'The execution is still running, but earlier events are no longer available. Check Jobs and its output before reopening the conversation. Retry checks the original execution.',
    ),
  ).toBe('执行仍在运行，但较早的事件已无法获取。重新打开会话前，请检查「任务」及其输出。点击「重试」会检查原执行。');
  expect(
    translate(
      'zh-CN',
      'The local connection closed before the original execution could be reattached. Check Jobs and its output before reopening this conversation.',
    ),
  ).toBe('尚未接回原执行，本地连接已关闭。重新打开此会话前，请检查「任务」及其输出。');
  expect(
    translate(
      'zh-CN',
      `${headline}\nOriginal node: compute-01\nConnected node: login-02\nConnection check: permission denied`,
    ),
  ).toBe(
    '此执行属于集群中的另一节点。请查看「任务」。点击「重试」会使用已配置的 SSH 别名重新连接原执行。\n原执行节点：compute-01\n当前连接节点：login-02\n连接检查：permission denied',
  );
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
