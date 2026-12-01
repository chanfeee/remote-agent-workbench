import type { ComposerReference } from '../../bridge/session';

const owners = new Set([
  'plugin://browser@openai-bundled',
  'plugin://browser@openai-curated-remote',
  'plugin://chrome@openai-bundled',
  'plugin://chrome-internal@openai-bundled',
  'plugin://chrome-dev@openai-bundled',
]);

const requiredFields = ['mention', 'browserId', 'tabId', 'title', 'url'];
const allowedFields = new Set([...requiredFields, 'source']);
const pastedMention =
  /plugin:\/\/(?:browser@openai-(?:bundled|curated-remote)|chrome(?:-(?:internal|dev))?@openai-bundled)\?[^\s<>"'`)]+/gu;

export interface ParsedTabMention {
  owner: string;
  reference: ComposerReference & { kind: 'tab' };
  browserId: string;
  tabId: string;
  title: string;
  url: string;
}

export interface PastedTabMention extends ParsedTabMention {
  start: number;
  end: number;
}

export function parseTabMention(value: string): ParsedTabMention | undefined {
  if (new TextEncoder().encode(value).length > 16 * 1024 || value.includes('#')) return undefined;
  const separator = value.indexOf('?');
  if (separator < 0) return undefined;
  const owner = value.slice(0, separator);
  if (!owners.has(owner)) return undefined;
  const query = value.slice(separator + 1);
  if (/%(?![0-9a-f]{2})/iu.test(query)) return undefined;
  const params = new URLSearchParams(query);
  const entries = [...params.entries()];
  if (entries.some(([name]) => !allowedFields.has(name))) return undefined;
  if (new Set(entries.map(([name]) => name)).size !== entries.length) return undefined;
  if (requiredFields.some((name) => !params.has(name))) return undefined;
  if (entries.length !== requiredFields.length + (params.has('source') ? 1 : 0)) return undefined;
  if (params.get('mention') !== 'tab-v1') return undefined;
  const source = params.get('source');
  if (source !== null && (owner !== 'plugin://browser@openai-bundled' || source !== 'extension')) return undefined;

  const browserId = params.get('browserId') ?? '';
  const tabId = params.get('tabId') ?? '';
  const title = params.get('title') ?? '';
  const url = params.get('url') ?? '';
  if (!browserId.trim() || !tabId.trim() || !url.trim() || [browserId, tabId, title, url].some(hasControl))
    return undefined;

  return {
    owner,
    browserId,
    tabId,
    title,
    url,
    reference: { kind: 'tab', name: title || url, path: value },
  };
}

export function pastedTabMentions(text: string): PastedTabMention[] {
  const results: PastedTabMention[] = [];
  for (const match of text.matchAll(pastedMention)) {
    const value = match[0];
    const parsed = parseTabMention(value);
    const start = match.index;
    if (!parsed || start === undefined) continue;
    results.push({ ...parsed, start, end: start + value.length });
  }
  return results;
}

export function selectablePastedTabMentions(text: string, installed: readonly ComposerReference[]) {
  const plugins = new Set(
    installed.filter((reference) => reference.kind === 'plugin').map((reference) => reference.path),
  );
  return pastedTabMentions(text).filter((mention) => plugins.has(mention.owner));
}

function hasControl(value: string) {
  return /[\u0000-\u001f\u007f-\u009f]/u.test(value);
}
