import { useI18n, type Message } from '../../i18n';
import { useEffect, useId, useRef, useState, type KeyboardEvent, type RefObject } from 'react';
import { call, failure } from '../../bridge/client';
import type { ComposerCatalog, ComposerReference } from '../../bridge/session';
import type { Entry } from '../../bridge/types';
import type { SlashCommand } from '../commands';
import { parseTabMention, pastedTabMentions, selectablePastedTabMentions, type PastedTabMention } from './tabReference';

export interface FileCompletionOptions {
  context?: string;
  sessionId?: string | null;
  text: string;
  input: RefObject<HTMLTextAreaElement | null>;
  setDraft: (text: string, expected?: string) => void;
  references?: ComposerReference[];
  setReferences?: (references: ComposerReference[]) => void;
}

type ReferenceSlashCommand = SlashCommand & {
  insertText: string;
  reference: ComposerReference;
};

type CatalogEntry = {
  items: ComposerReference[];
  warnings: string[];
  error?: string;
  loading?: boolean;
};

type Candidate =
  | { kind: 'file'; key: string; value: string; token: string }
  | { kind: 'directory'; key: string; value: string; token: string }
  | { kind: 'reference'; key: string; reference: ComposerReference; token: string }
  | { kind: 'pasted-tab'; key: string; mention: PastedTabMention; token: string };

function referenceToken(reference: ComposerReference) {
  return `${reference.kind === 'skill' ? '$' : '@'}${reference.name}`;
}

function referenceIdentity(reference: ComposerReference) {
  return `${reference.kind}\u0000${reference.path}`;
}

function sameReferences(left: readonly ComposerReference[], right: readonly ComposerReference[]) {
  return (
    left.length === right.length &&
    left.every((reference, index) => {
      const other = right[index];
      return other && reference.kind === other.kind && reference.name === other.name && reference.path === other.path;
    })
  );
}

export function retainReferences(references: readonly ComposerReference[], text: string) {
  const remaining = new Map<string, number>();
  for (const reference of references) {
    const token = referenceToken(reference);
    if (!remaining.has(token)) {
      const escaped = token.replace(/[.*+?^${}()|[\]\\]/gu, '\\$&');
      const matches = [...text.matchAll(new RegExp(`(?:^|\\s)${escaped}(?=$|[^\\p{L}\\p{N}_-])`, 'gu'))];
      remaining.set(token, matches.length);
    }
  }
  return references.filter((reference) => {
    const token = referenceToken(reference);
    const count = remaining.get(token) ?? 0;
    if (!count) return false;
    remaining.set(token, count - 1);
    return true;
  });
}

function kindLabel(reference: ComposerReference): Message | null {
  if (reference.kind === 'host') {
    if (parseTabMention(reference.path)) return 'Browser tab';
    if (reference.path.startsWith('chatgpt-conversation://')) return 'ChatGPT';
    if (reference.path.startsWith('space://')) return 'Space';
    return 'Host';
  }
  switch (reference.kind) {
    case 'skill':
      return 'Skill';
    case 'app':
      return 'App';
    case 'plugin':
      return 'Plugin';
    case 'subagent':
      return 'Subagent';
    case 'thread':
      return 'Thread';
    case 'resource':
      return 'MCP resource';
    case 'tab':
      return 'Browser tab';
    default:
      return null;
  }
}

function normalizeCatalog(value: ComposerCatalog | undefined): CatalogEntry {
  return {
    items: Array.isArray(value?.items) ? value.items : [],
    warnings: Array.isArray(value?.warnings) ? value.warnings : [],
  };
}

export function useFileCompletion({
  context,
  sessionId,
  text,
  input,
  setDraft,
  references,
  setReferences,
}: FileCompletionOptions) {
  const { t } = useI18n();
  const id = useId();
  const [caret, setCaret] = useState(-1);
  const [composing, setComposing] = useState(false);
  const [dismissed, setDismissed] = useState('');
  const [dismissedTabs, setDismissedTabs] = useState('');
  const [fileResult, setFileResult] = useState<{
    key: string;
    paths: string[];
    directories: string[];
    error?: string;
  }>();
  const [catalogs, setCatalogs] = useState<Record<string, CatalogEntry>>({});
  const [selected, setSelected] = useState(0);
  const requestCache = useRef(new Map<string, Promise<CatalogEntry>>());
  const referenceState = useRef<ComposerReference[]>(references ?? []);
  const referencePropKey = useRef(JSON.stringify(references ?? []));
  const catalogScope = JSON.stringify([sessionId ?? null, context ?? null]);

  // References are draft state. Only selections create entries; ordinary pasted tokens never do.
  // Keep selected references only while their corresponding visible token remains in the draft.
  const propKey = JSON.stringify(references ?? []);
  useEffect(() => {
    if (propKey !== referencePropKey.current) {
      referencePropKey.current = propKey;
      referenceState.current = references ?? [];
    }
    const next = retainReferences(referenceState.current, text);
    if (!sameReferences(referenceState.current, next)) {
      referenceState.current = next;
      referencePropKey.current = JSON.stringify(next);
      setReferences?.(next);
    }
  }, [propKey, references, setReferences, text]);

  const match = caret >= 0 && !composing ? /(?:^|\s)([@$])([^\s@$]*)$/u.exec(text.slice(0, caret)) : null;
  const trigger = match?.[1];
  const query = match?.[2];
  const start = query === undefined ? -1 : caret - query.length - 1;
  const key = query === undefined ? '' : JSON.stringify([catalogScope, trigger, start, query]);
  const active = key !== '' && key !== dismissed;
  const slashDiscovery = caret === text.length && caret >= 0 && !composing && /^\/[\w:-]*$/u.test(text.slice(0, caret));
  const pastedTabs = caret >= 0 ? pastedTabMentions(text) : [];
  const pastedTabsKey = JSON.stringify(pastedTabs.map((mention) => [mention.reference.path, mention.start]));
  const needsMentions = (active && trigger === '@') || pastedTabs.length > 0;
  const needsSkills = (active && (trigger === '@' || trigger === '$')) || slashDiscovery;
  const mentionsKey = JSON.stringify([catalogScope, 'mentions']);
  const skillsKey = JSON.stringify([catalogScope, 'skills']);
  const mentionCatalog = catalogs[mentionsKey];
  const skillCatalog = catalogs[skillsKey];

  useEffect(() => {
    if (!active || trigger !== '@' || !context || query === undefined) return;
    let stale = false;
    const slash = query.lastIndexOf('/');
    const directory = slash < 0 ? '' : query.slice(0, slash);
    const directoryPrefix = slash < 0 ? query : query.slice(slash + 1);
    const timer = setTimeout(() => {
      let errorMessage: string | undefined;
      void Promise.all([
        call('file_find', { context, query, limit: 12 }).then(
          ({ paths }) => paths,
          (error) => {
            errorMessage = failure(error).message;
            return [] as string[];
          },
        ),
        call('file_list', { context, path: directory }).then(
          (page) =>
            (Array.isArray(page?.entries) ? page.entries : [])
              .filter(
                (entry: Entry) =>
                  entry.directory &&
                  !entry.symlink &&
                  entry.name.toLocaleLowerCase().includes(directoryPrefix.toLocaleLowerCase()),
              )
              .map((entry: Entry) => entry.path),
          (error) => {
            errorMessage ??= failure(error).message;
            return [] as string[];
          },
        ),
      ]).then(([paths, directories]) => {
        if (!stale) {
          setSelected(0);
          setFileResult({ key, paths, directories, error: errorMessage });
        }
      });
    }, 150);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  }, [active, context, key, query, trigger]);

  useEffect(() => {
    const required: Array<['mentions' | 'skills', boolean]> = [
      ['mentions', needsMentions],
      ['skills', needsSkills],
    ];
    for (const [kind, needed] of required) {
      if (!needed) continue;
      const resultKey = kind === 'mentions' ? mentionsKey : skillsKey;
      if (catalogs[resultKey]) continue;
      let request = requestCache.current.get(resultKey);
      if (!request) {
        request = call('composer_catalog', { sessionId: sessionId ?? null, context: context ?? null, kind }).then(
          (value) => normalizeCatalog(value),
          (error) => ({ items: [], warnings: [], error: failure(error).message }),
        );
        requestCache.current.set(resultKey, request);
      }
      setCatalogs((current) =>
        current[resultKey] ? current : { ...current, [resultKey]: { items: [], warnings: [], loading: true } },
      );
      void request.then((value) => setCatalogs((current) => ({ ...current, [resultKey]: value })));
    }
  }, [catalogs, context, mentionsKey, needsMentions, needsSkills, sessionId, skillsKey]);

  const paths = active && trigger === '@' && fileResult?.key === key ? fileResult.paths : [];
  const directories = active && trigger === '@' && fileResult?.key === key ? fileResult.directories : [];
  const referencesForMenu = active
    ? [
        ...(trigger === '@' ? (mentionCatalog?.items ?? []) : []),
        ...(trigger === '@' || trigger === '$' ? (skillCatalog?.items ?? []) : []),
      ].filter(
        (reference, index, all) =>
          all.findIndex((item) => referenceIdentity(item) === referenceIdentity(reference)) === index,
      )
    : [];
  const filteredReferences = referencesForMenu.filter((reference) => {
    if (trigger === '$' && reference.kind !== 'skill') return false;
    const text = `${reference.name}\n${reference.path}`.toLocaleLowerCase();
    return !query || text.includes(query.toLocaleLowerCase());
  });
  const pendingTabMentions =
    pastedTabsKey !== dismissedTabs
      ? selectablePastedTabMentions(text, mentionCatalog?.items ?? []).filter(
          (mention) =>
            !referenceState.current.some(
              (reference) => reference.kind === 'tab' && reference.path === mention.reference.path,
            ),
        )
      : [];
  const candidates: Candidate[] = [
    ...paths.map((path) => ({ kind: 'file' as const, key: `file:${path}`, value: path, token: `@${path}` })),
    ...directories.map((path) => ({
      kind: 'directory' as const,
      key: `directory:${path}`,
      value: path,
      token: `@${path}/`,
    })),
    ...filteredReferences.map((reference) => ({
      kind: 'reference' as const,
      key: `reference:${referenceIdentity(reference)}`,
      reference,
      token: referenceToken(reference),
    })),
    ...pendingTabMentions.map((mention) => ({
      kind: 'pasted-tab' as const,
      key: `pasted-tab:${mention.reference.path}:${mention.start}`,
      mention,
      token: referenceToken(mention.reference),
    })),
  ];
  const selectedIndex = candidates.length ? selected % candidates.length : 0;
  const selectedId = candidates[selectedIndex] ? `${id}-${selectedIndex}` : undefined;
  const tabCandidateKey = JSON.stringify(pendingTabMentions.map((mention) => [mention.reference.path, mention.start]));
  const referenceCommands: ReferenceSlashCommand[] = (skillCatalog?.items ?? [])
    .filter((reference) => reference.kind === 'skill' && /^[\w:-]+$/u.test(reference.name))
    .filter(
      (reference, index, all) =>
        all.findIndex((item) => item.kind === reference.kind && item.name === reference.name) === index,
    )
    .map((reference) => ({
      name: reference.name,
      description: 'Skill',
      insertText: `$${reference.name} `,
      reference,
    }));

  useEffect(() => {
    if (selectedId) document.getElementById(selectedId)?.scrollIntoView({ block: 'nearest' });
  }, [selectedId]);
  useEffect(() => {
    setSelected(0);
  }, [key, tabCandidateKey]);

  const insert = (candidate: Candidate) => {
    const isPastedTab = candidate.kind === 'pasted-tab';
    const insertionStart = isPastedTab ? candidate.mention.start : start;
    const end = isPastedTab ? candidate.mention.end : caret + (/^[^\s@$]*/u.exec(text.slice(caret))?.[0].length ?? 0);
    const token = isPastedTab ? referenceToken(candidate.mention.reference) : candidate.token;
    const insertion = candidate.kind === 'directory' ? token : `${token} `;
    const value = text.slice(0, insertionStart) + insertion + text.slice(end).replace(/^ /u, '');
    const position = insertionStart + insertion.length;
    setCaret(position);
    setDismissed(key);
    if (candidate.kind === 'pasted-tab') setDismissedTabs(pastedTabsKey);
    const reference =
      candidate.kind === 'reference'
        ? candidate.reference
        : candidate.kind === 'pasted-tab'
          ? candidate.mention.reference
          : null;
    if (reference) {
      const current = referenceState.current;
      const identity = referenceIdentity(reference);
      if (!current.some((reference) => referenceIdentity(reference) === identity)) {
        const next = [...current, reference];
        referenceState.current = next;
        referencePropKey.current = JSON.stringify(next);
        setReferences?.(next);
      }
    }
    setDraft(value, text);
    requestAnimationFrame(() => {
      if (input.current?.value === value) {
        input.current.focus();
        input.current.setSelectionRange(position, position);
      }
    });
  };

  const onKey = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === 'Escape' && (active || pendingTabMentions.length > 0)) {
      event.preventDefault();
      if (active) setDismissed(key);
      if (pendingTabMentions.length > 0) setDismissedTabs(pastedTabsKey);
      return true;
    }
    if (!candidates.length) return false;
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      setSelected((value) => (value + (event.key === 'ArrowDown' ? 1 : -1) + candidates.length) % candidates.length);
    } else if (event.key === 'Tab' || (event.key === 'Enter' && !event.shiftKey)) {
      event.preventDefault();
      if (!event.repeat && candidates[selectedIndex]) insert(candidates[selectedIndex]);
    } else return false;
    return true;
  };

  const visibleError =
    (active && (fileResult?.key === key ? fileResult.error : undefined)) ||
    (needsMentions ? (mentionCatalog?.error ?? mentionCatalog?.warnings.join('\n')) : undefined) ||
    (needsSkills ? (skillCatalog?.error ?? skillCatalog?.warnings.join('\n')) : undefined);

  return {
    selection: (element: HTMLTextAreaElement) => {
      setCaret(element.selectionStart === element.selectionEnd ? element.selectionStart : -1);
    },
    setComposing,
    dismiss: () => setCaret(-1),
    reset: () => {
      setDismissed('');
      setDismissedTabs('');
    },
    onKey,
    controls: candidates.length ? id : undefined,
    selected: selectedId,
    error: visibleError,
    menu: candidates.length > 0 && (
      <div className="slash-menu file-completions" role="listbox" id={id} aria-label={t('Workspace files')}>
        {candidates.map((candidate, index) => {
          const label =
            candidate.kind === 'reference'
              ? candidate.reference.name
              : candidate.kind === 'pasted-tab'
                ? candidate.mention.reference.name
                : candidate.value;
          const detail =
            candidate.kind === 'reference'
              ? candidate.reference.path
              : candidate.kind === 'pasted-tab'
                ? candidate.mention.owner
                : undefined;
          const badge =
            candidate.kind === 'reference'
              ? kindLabel(candidate.reference)
              : candidate.kind === 'pasted-tab'
                ? 'Browser tab'
                : candidate.kind === 'file'
                  ? 'File'
                  : candidate.kind === 'directory'
                    ? 'Folder'
                    : null;
          return (
            <button
              type="button"
              role="option"
              id={`${id}-${index}`}
              aria-selected={index === selectedIndex}
              key={candidate.key}
              title={detail}
              onMouseDown={(event) => event.preventDefault()}
              onMouseEnter={() => setSelected(index)}
              onClick={() => insert(candidate)}
            >
              <span>{label}</span>
              {badge && <small className="completion-kind">{t(badge)}</small>}
              {detail && <small className="completion-detail">{detail}</small>}
            </button>
          );
        })}
      </div>
    ),
    referenceCommands,
  };
}
