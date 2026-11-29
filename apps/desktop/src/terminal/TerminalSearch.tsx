import { useI18n } from '../i18n';
import type { Terminal } from '@xterm/xterm';
import { ChevronDown, ChevronUp, X } from 'lucide-react';
import { useEffect, useState, type Ref } from 'react';
import { IconButton } from '../ui/controls';
import { findTerminalMatches, type TerminalMatch } from './terminalMatches';

export function TerminalSearch({
  term,
  input,
  onClose,
}: {
  term: Terminal;
  input: Ref<HTMLInputElement>;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [query, setQuery] = useState('');
  const [matches, setMatches] = useState<TerminalMatch[]>([]);
  const [index, setIndex] = useState(-1);

  useEffect(() => {
    if (!query) return;
    let frame: number | undefined;
    const refresh = () => {
      if (frame !== undefined) return;
      frame = requestAnimationFrame(() => {
        frame = undefined;
        const found = findTerminalMatches(term.buffer.active, term.cols, query);
        const selection = term.getSelectionPosition();
        setMatches(found);
        setIndex(found.findIndex((hit) => hit.row === selection?.start.y && hit.column === selection.start.x));
      });
    };
    const writes = term.onWriteParsed(refresh);
    const resizes = term.onResize(refresh);
    const buffers = term.buffer.onBufferChange(refresh);
    return () => {
      if (frame !== undefined) cancelAnimationFrame(frame);
      writes.dispose();
      resizes.dispose();
      buffers.dispose();
    };
  }, [term, query]);

  function select(found: TerminalMatch[], next: number) {
    setIndex(next);
    const hit = found[next];
    if (hit) {
      term.scrollToLine(hit.row);
      term.select(hit.column, hit.row, hit.length);
    } else {
      term.clearSelection();
    }
  }

  function navigate(direction: number) {
    if (!matches.length) return;
    const start = index === -1 && direction < 0 ? 0 : index;
    select(matches, (start + direction + matches.length) % matches.length);
  }

  function close() {
    term.clearSelection();
    term.focus();
    onClose();
  }

  return (
    <div
      className="terminal-search"
      role="search"
      aria-label={t('Terminal output')}
      onKeyDown={(event) => {
        if (event.key === 'Escape') {
          event.preventDefault();
          close();
        } else if (event.key === 'Enter' && event.target instanceof HTMLInputElement) {
          event.preventDefault();
          navigate(event.shiftKey ? -1 : 1);
        }
      }}
    >
      <input
        ref={input}
        autoFocus
        aria-label={t('Find in terminal')}
        placeholder={t('Find in terminal')}
        value={query}
        onChange={(event) => {
          const value = event.target.value;
          const found = findTerminalMatches(term.buffer.active, term.cols, value);
          setQuery(value);
          setMatches(found);
          select(found, found.length ? 0 : -1);
        }}
      />
      <span role="status">
        {query &&
          (index < 0
            ? t('{count} matches', { count: matches.length })
            : t('{index} of {total}', { index: index + 1, total: matches.length }))}
      </span>
      <IconButton label={t('Previous match')} disabled={!matches.length} onClick={() => navigate(-1)}>
        <ChevronUp size={14} />
      </IconButton>
      <IconButton label={t('Next match')} disabled={!matches.length} onClick={() => navigate(1)}>
        <ChevronDown size={14} />
      </IconButton>
      <IconButton label={t('Close terminal search')} onClick={close}>
        <X size={14} />
      </IconButton>
    </div>
  );
}
