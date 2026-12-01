import { useCallback, useRef, useState } from 'react';
import { call, operationId } from '../bridge/client';
import type { TerminalPanel, TerminalTab } from './TerminalPanel';

type TerminalContext = { server: string; id?: string };

export function useTerminals({
  visible,
  onVisibility,
}: {
  visible: boolean;
  onVisibility: (visible: boolean) => void;
}) {
  const [tabs, setTabs] = useState<TerminalTab[]>([]);
  const [Panel, setPanel] = useState<typeof TerminalPanel | null>(null);
  const [selected, setSelected] = useState<Record<string, string>>({});
  const current = useRef(tabs);
  current.current = tabs;
  const pending = useRef(new Map<string, Promise<void>>());
  const open = (workspace: TerminalContext, force = false, replace?: TerminalTab): Promise<void> => {
    const key = replace ? `tab:${replace.id}` : `server:${workspace.server}`;
    const running = pending.current.get(key);
    if (running) return running;
    onVisibility(true);
    const existing = current.current.filter((t) => t.server === workspace.server && !t.closed);
    if (!force && existing.length) {
      setSelected((previous) => ({
        ...previous,
        [workspace.server]: existing.find((t) => t.id === previous[workspace.server])?.id ?? existing.at(-1)!.id,
      }));
      return Promise.resolve();
    }
    const task = (async () => {
      const operation = operationId();
      try {
        // Register the output listener before the native terminal can send its first bytes.
        const { TerminalPanel } = await import('./TerminalPanel');
        if (replace) await call('terminal_close', { id: replace.id });
        const result = await call('terminal_open', {
          operationId: operation,
          target: workspace.id
            ? { kind: 'files', context: workspace.id }
            : { kind: 'server', server: workspace.server },
          columns: 100,
          rows: 20,
        });
        const previous = replace && current.current.find((tab) => tab.id === replace.id);
        if (replace && !previous) {
          await call('terminal_close', { id: result.id });
          return;
        }
        const tab: TerminalTab = {
          ...result,
          workspace: workspace.id ?? null,
          title: previous && previous.title !== previous.path ? previous.title : result.path,
          closed: false,
        };
        current.current = previous
          ? current.current.map((entry) => (entry.id === previous.id ? tab : entry))
          : [...current.current, tab];
        setTabs(current.current);
        setPanel(() => TerminalPanel);
        setSelected((previous) => ({ ...previous, [workspace.server]: result.id }));
      } finally {
        pending.current.delete(key);
      }
    })();
    pending.current.set(key, task);
    return task;
  };
  const close = async (id: string) => {
    await call('terminal_close', { id });
    current.current = current.current.filter((t) => t.id !== id);
    setTabs(current.current);
  };
  const ended = useCallback((id: string) => {
    current.current = current.current.map((t) => (t.id === id ? { ...t, closed: true } : t));
    setTabs(current.current);
  }, []);
  return {
    tabs,
    TerminalPanel: Panel,
    selected,
    open,
    reconnect: (tab: TerminalTab) => open({ server: tab.server, id: tab.workspace ?? undefined }, true, tab),
    rename: (id: string, title: string) => {
      const name = title.trim();
      if (!name) return;
      current.current = current.current.map((tab) => (tab.id === id ? { ...tab, title: name } : tab));
      setTabs(current.current);
    },
    close,
    ended,
    select: (workspace: string, id: string) => setSelected((previous) => ({ ...previous, [workspace]: id })),
    toggle: (workspace: TerminalContext) => {
      if (visible && current.current.some((t) => t.server === workspace.server && !t.closed)) {
        onVisibility(false);
        return Promise.resolve();
      }
      return open(workspace);
    },
  };
}
