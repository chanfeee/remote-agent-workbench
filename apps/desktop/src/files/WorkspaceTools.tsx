import { useI18n } from '../i18n';
import { useEffect, useState } from 'react';
import { FileSearch, Search } from 'lucide-react';
import { modifierKey } from '../bridge/platform';
import type { EditorLocation } from '../bridge/editor';
import type { FileContext } from '../bridge/files';
import { IconButton } from '../ui/controls';
import { QuickOpen } from './QuickOpen';
import { WorkspaceSearch } from './WorkspaceSearch';
import './workspace-tools.css';

export function WorkspaceTools({
  context,
  onOpen,
}: {
  context: FileContext | null;
  onOpen: (context: FileContext, path: string, location?: EditorLocation) => void;
}) {
  const { t } = useI18n();
  const [tool, setTool] = useState<'quick' | 'text' | null>(null);
  useEffect(() => {
    if (!context) return;
    const keyboard = (event: KeyboardEvent) => {
      if ((!event.metaKey && !event.ctrlKey) || event.altKey || document.querySelector('[role=dialog]')) return;
      const key = event.key.toLowerCase();
      if (key === 'p' && !event.shiftKey) setTool('quick');
      else if (key === 'f' && event.shiftKey) setTool('text');
      else return;
      event.preventDefault();
      event.stopPropagation();
    };
    document.addEventListener('keydown', keyboard, true);
    return () => document.removeEventListener('keydown', keyboard, true);
  }, [context]);
  const close = () => setTool(null);
  const open = (path: string, location?: EditorLocation) => {
    if (context) onOpen(context, path, location);
    close();
  };
  const active = context && { context: context.id, onOpen: open, onClose: close };
  return (
    <>
      <IconButton
        label={t('Quick Open ({shortcut})', { shortcut: modifierKey + 'P' })}
        disabled={!context}
        onClick={() => setTool('quick')}
      >
        <FileSearch size={16} />
      </IconButton>
      <IconButton
        label={t('Workspace Search ({shortcut})', { shortcut: modifierKey + 'Shift+F' })}
        disabled={!context}
        onClick={() => setTool('text')}
      >
        <Search size={16} />
      </IconButton>
      {active && tool === 'quick' && <QuickOpen key={active.context} {...active} />}
      {active && tool === 'text' && <WorkspaceSearch key={active.context} {...active} />}
    </>
  );
}
