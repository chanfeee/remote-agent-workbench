import { useI18n } from '../../i18n';
import { useEffect, useId, useState, type KeyboardEvent, type RefObject } from 'react';
import { call, failure } from '../../bridge/client';

export function useFileCompletion(
  context: string | undefined,
  text: string,
  input: RefObject<HTMLTextAreaElement | null>,
  setDraft: (text: string, expected?: string) => void,
) {
  const { t } = useI18n();
  const id = useId();
  const [caret, setCaret] = useState(-1);
  const [composing, setComposing] = useState(false);
  const [dismissed, setDismissed] = useState('');
  const [result, setResult] = useState<{ key: string; paths: string[]; error?: string }>();
  const [selected, setSelected] = useState(0);
  const match = Boolean(context) && caret >= 0 && !composing ? /(?:^|\s)@([^\s@]*)$/u.exec(text.slice(0, caret)) : null;
  const query = match?.[1];
  const start = query === undefined ? -1 : caret - query.length - 1;
  const key = query === undefined ? '' : JSON.stringify([context, start, query]);
  const active = key !== '' && key !== dismissed;
  const paths = active && result?.key === key ? result.paths : [];
  const selectedId = paths[selected] ? `${id}-${selected}` : undefined;
  useEffect(() => {
    if (selectedId) document.getElementById(selectedId)?.scrollIntoView({ block: 'nearest' });
  }, [selectedId]);
  useEffect(() => {
    if (!active || !context || query === undefined) return;
    let stale = false;
    const timer = setTimeout(() => {
      void call('file_find', { context, query, limit: 12 }).then(
        ({ paths }) => {
          if (!stale) {
            setSelected(0);
            setResult({ key, paths });
          }
        },
        (error) => {
          if (!stale) setResult({ key, paths: [], error: failure(error).message });
        },
      );
    }, 150);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  }, [active, context, key, query]);

  const insert = (path: string) => {
    const end = caret + (/^[^\s@]*/u.exec(text.slice(caret))?.[0].length ?? 0);
    const reference = `@${path} `;
    const value = text.slice(0, start) + reference + text.slice(end).replace(/^ /, '');
    const position = start + reference.length;
    setCaret(position);
    setDismissed(key);
    setDraft(value, text);
    requestAnimationFrame(() => {
      if (input.current?.value === value) {
        input.current.focus();
        input.current.setSelectionRange(position, position);
      }
    });
  };
  const onKey = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === 'Escape' && active) {
      event.preventDefault();
      setDismissed(key);
      return true;
    }
    if (!paths.length) return false;
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      setSelected((value) => (value + (event.key === 'ArrowDown' ? 1 : -1) + paths.length) % paths.length);
    } else if (event.key === 'Tab' || (event.key === 'Enter' && !event.shiftKey)) {
      event.preventDefault();
      if (!event.repeat && paths[selected]) insert(paths[selected]);
    } else return false;
    return true;
  };
  return {
    selection: (element: HTMLTextAreaElement) => {
      setCaret(element.selectionStart === element.selectionEnd ? element.selectionStart : -1);
    },
    setComposing,
    dismiss: () => setCaret(-1),
    reset: () => setDismissed(''),
    onKey,
    controls: paths.length ? id : undefined,
    selected: selectedId,
    error: active && result?.key === key ? result.error : undefined,
    menu: paths.length > 0 && (
      <div className="slash-menu file-completions" role="listbox" id={id} aria-label={t('Workspace files')}>
        {paths.map((path, index) => (
          <button
            type="button"
            role="option"
            id={`${id}-${index}`}
            aria-selected={index === selected}
            key={path}
            onMouseDown={(event) => event.preventDefault()}
            onMouseEnter={() => setSelected(index)}
            onClick={() => insert(path)}
          >
            <span>{path}</span>
          </button>
        ))}
      </div>
    ),
  };
}
