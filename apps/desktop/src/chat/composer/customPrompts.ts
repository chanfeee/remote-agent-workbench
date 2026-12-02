import { t } from '../../i18n';
import { useEffect, useState } from 'react';
import { call, failure } from '../../bridge/client';

type Prompt = { name: string; description: string; hint: string; body: string };

export function expandPrompt(prompt: Prompt, argument: string): string {
  const words: string[] = [];
  let word = '',
    quote = '',
    started = false;
  for (let i = 0; i < argument.length; i++) {
    const char = argument[i];
    if (char === '\\' && quote !== "'" && i + 1 < argument.length && /[\s"'\\]/u.test(argument[i + 1])) {
      word += argument[++i];
      started = true;
    } else if (quote && char === quote) {
      quote = '';
    } else if (!quote && (char === '"' || char === "'")) {
      quote = char;
      started = true;
    } else if (!quote && /\s/u.test(char)) {
      if (started) words.push(word);
      word = '';
      started = false;
    } else {
      word += char;
      started = true;
    }
  }
  if (quote) throw new Error(t('Close the quoted prompt argument before continuing.'));
  if (started) words.push(word);
  const named = new Map<string, string>();
  for (const w of words) {
    const i = w.indexOf('=');
    if (i > 0) named.set(w.slice(0, i), w.slice(i + 1));
  }
  return prompt.body.replace(/\$(\$|[1-9](?![0-9])|[A-Z_][A-Z0-9_]*)/g, (_, key: string) => {
    if (key === '$') return '$';
    if (key === 'ARGUMENTS') return argument.trim();
    const value = /^[1-9]$/.test(key) ? words[Number(key) - 1] : named.get(key);
    if (value === undefined) throw new Error(t('Missing prompt argument: {name}', { name: key }));
    return value;
  });
}

export function useCustomPrompts(draft: string) {
  const [entries, setEntries] = useState<Prompt[]>([]);
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(false);
  const active = draft.startsWith('/');
  useEffect(() => {
    if (!active) return;
    let current = true;
    setLoading(true);
    void call('composer_prompts', {})
      .then(
        (items) => {
          if (current) {
            setEntries(items);
            setError('');
          }
        },
        (e) => {
          if (current) {
            setError(failure(e).message);
            setEntries([]);
          }
        },
      )
      .finally(() => {
        if (current) setLoading(false);
      });
    return () => {
      current = false;
    };
  }, [active]);
  return {
    commands: entries.map((p) => ({
      name: 'prompts:' + p.name,
      description: [p.description, p.hint].filter(Boolean).join(' · '),
      acceptsArgument: true,
    })),
    error: active ? error : '',
    loading: active && loading,
    async expand(name: string, argument: string) {
      const currentEntries = await call('composer_prompts', {});
      setEntries(currentEntries);
      setError('');
      const prompt = currentEntries.find((p) => 'prompts:' + p.name === name);
      if (!prompt) throw new Error(t('This custom prompt is no longer available.'));
      return expandPrompt(prompt, argument);
    },
  };
}
