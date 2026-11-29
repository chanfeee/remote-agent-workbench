import { useI18n } from '../i18n';
import { useEffect, useState } from 'react';
import { FileSearch, GitBranch, Search } from 'lucide-react';
import { modifierKey } from '../bridge/platform';
import type { FileContext } from '../bridge/files';
import { IconButton } from '../ui/controls';
import { GitChanges } from './GitChanges';
import { QuickOpen } from './QuickOpen';
import { WorkspaceSearch } from './WorkspaceSearch';
import './workspace-tools.css';

export function WorkspaceTools({
  context,
  onOpen,
}: {
  context: FileContext | null;
  onOpen: (context: FileContext, path: string) => void;
}) {
  const { t } = useI18n();
  const [tool, setTool] = useState<'quick' | 'text' | 'git' | null>(null);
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
  const open = (path: string) => {
    if (context) onOpen(context, path);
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
      <IconButton label={t('Workspace Git Changes')} disabled={!context} onClick={() => setTool('git')}>
        <GitBranch size={16} />
      </IconButton>
      {active && tool === 'quick' && <QuickOpen key={active.context} {...active} />}
      {active && tool === 'text' && <WorkspaceSearch key={active.context} {...active} />}
      {active && tool === 'git' && <GitChanges key={active.context} {...active} />}
    </>
  );
}
