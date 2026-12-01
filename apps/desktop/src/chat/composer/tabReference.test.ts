import { expect, it } from 'vitest';
import type { ComposerReference } from '../../bridge/session';
import { parseTabMention, pastedTabMentions, selectablePastedTabMentions } from './tabReference';

const inApp =
  'plugin://browser@openai-bundled?mention=tab-v1&browserId=iab-42&tabId=tab-7&title=Example%20page&url=https%3A%2F%2Fexample.com%2F';
const external =
  'plugin://browser@openai-bundled?mention=tab-v1&source=extension&browserId=extension-3&tabId=19&title=Docs&url=https%3A%2F%2Fdocs.example.com%2F';

it('parses an in-app snapshot without treating it as live inventory', () => {
  const parsed = parseTabMention(inApp);
  expect(parsed).toMatchObject({
    owner: 'plugin://browser@openai-bundled',
    browserId: 'iab-42',
    tabId: 'tab-7',
    title: 'Example page',
    url: 'https://example.com/',
    reference: { kind: 'tab', name: 'Example page', path: inApp },
  });
});

it('supports only the documented browser-tab owner schemes and source combinations', () => {
  const links = [
    'plugin://browser@openai-curated-remote?mention=tab-v1&browserId=b&tabId=t&title=x&url=https%3A%2F%2Fexample.com',
    external,
    'plugin://chrome@openai-bundled?mention=tab-v1&browserId=b&tabId=t&title=x&url=https%3A%2F%2Fexample.com',
    'plugin://chrome-internal@openai-bundled?mention=tab-v1&browserId=b&tabId=t&title=x&url=https%3A%2F%2Fexample.com',
    'plugin://chrome-dev@openai-bundled?mention=tab-v1&browserId=b&tabId=t&title=x&url=https%3A%2F%2Fexample.com',
  ];
  expect(links.every((link) => parseTabMention(link))).toBe(true);
  expect(
    parseTabMention(
      'plugin://chrome@openai-bundled?mention=tab-v1&source=extension&browserId=b&tabId=t&title=x&url=https%3A%2F%2Fexample.com',
    ),
  ).toBeUndefined();
});

it('rejects malformed, ambiguous, or unsupported tab snapshots', () => {
  const links = [
    'plugin://browser@unknown?mention=tab-v1&browserId=b&tabId=t&title=x&url=https%3A%2F%2Fexample.com',
    'plugin://browser@openai-bundled?mention=tab-v2&browserId=b&tabId=t&title=x&url=https%3A%2F%2Fexample.com',
    'plugin://browser@openai-bundled?mention=tab-v1&browserId=b&browserId=other&tabId=t&title=x&url=https%3A%2F%2Fexample.com',
    'plugin://browser@openai-bundled?mention=tab-v1&browserId=b&tabId=t&title=x&url=https%3A%2F%2Fexample.com&extra=1',
    'plugin://browser@openai-bundled?mention=tab-v1&browserId=b&tabId=t&title=x&url=https%3A%2F%2Fexample.com%ZZ',
  ];
  expect(links.every((link) => parseTabMention(link) === undefined)).toBe(true);
});

it('offers a pasted snapshot only when its exact owning plugin is installed', () => {
  const text = `Read this: ${inApp} and also ${external}`;
  const two = pastedTabMentions(text);
  expect(two).toHaveLength(2);
  expect(selectablePastedTabMentions(text, [])).toEqual([]);

  const installed: ComposerReference[] = [{ kind: 'plugin', name: 'Browser', path: 'plugin://browser@openai-bundled' }];
  expect(selectablePastedTabMentions(text, installed)).toHaveLength(2);
  expect(
    selectablePastedTabMentions(text, [{ kind: 'plugin', name: 'Chrome', path: 'plugin://chrome@openai-bundled' }]),
  ).toEqual([]);
});
