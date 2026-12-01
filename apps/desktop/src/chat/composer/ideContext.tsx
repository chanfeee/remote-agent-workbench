import { createContext, useContext, useState, type ReactNode } from 'react';
import type { FileContext } from '../../bridge/files';
import { remotePath, visibleIn, within } from '../../files/context';
import { selectedEditorText } from '../../files/editorView';
import { isText } from '../../files/tabs';
import type { useFiles } from '../../files/useFiles';

type Sharing = { available: boolean; enabled: boolean; toggle: () => void; annotate: (text: string) => string };
const IdeContext = createContext<Sharing>({ available: false, enabled: false, toggle() {}, annotate: (text) => text });
export const useIdeContext = () => useContext(IdeContext);

export function IdeContextProvider({
  scope,
  workspace,
  files,
  visible,
  children,
}: {
  scope: string | null | undefined;
  workspace?: FileContext | null;
  files: Pick<ReturnType<typeof useFiles>, 'tabs' | 'selected' | 'diff'>;
  visible: boolean;
  children: ReactNode;
}) {
  const [sharing, setSharing] = useState<Record<string, boolean>>({});
  const tabs = files.tabs.filter((tab) => visibleIn(workspace ?? null, tab));
  const active = tabs.find((tab) => workspace && tab.key === files.selected[workspace.id]) ?? tabs.at(-1);
  const file = active && isText(active) && !active.pendingMove ? active : undefined;
  const path = file && remotePath(file.root, file.path);
  const available = Boolean(
    scope && workspace && path && within(workspace.path, path) && visible && files.diff?.workspace !== workspace.id,
  );
  const enabled = Boolean(scope && sharing[scope]);
  const value: Sharing = {
    available,
    enabled,
    toggle() {
      if (scope && (enabled || available)) setSharing((old) => ({ ...old, [scope]: !old[scope] }));
    },
    annotate(text) {
      if (!enabled || !available || !file) return text;
      const selection = selectedEditorText(file.key);
      return text + '\n\nRAW editor context (selected in this chat):\n' + JSON.stringify({ path, selection });
    },
  };
  return <IdeContext.Provider value={value}>{children}</IdeContext.Provider>;
}
