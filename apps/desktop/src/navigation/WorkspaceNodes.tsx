import { useI18n } from '../i18n';
import { ChevronDown, ChevronRight, Circle, MessageSquare, Pin } from 'lucide-react';
import type { CachedSession, Workspace } from '../bridge/types';
import { LastActive } from '../chat/LastActive';
import { Menu, type MenuItem } from '../ui/controls';
import { FolderIcon } from '../ui/FolderIcon';
import { RowMenu } from '../ui/RowMenu';
import { copyTreeText, type TreeContext } from './treeActions';
import type { PathNode } from './workspaceTree';

export function WorkspaceNodes({ node, level, ...tree }: TreeContext & { node: PathNode; level: number }) {
  const { t } = useI18n();
  const { selection, actions, collapsed, toggle, searching } = tree;
  const workspace = node.workspace;
  const expanded = !collapsed.has(node.key);
  const target = selection.current;
  const current = target?.server === node.server && target.path === node.path;
  const hostname = current && 'id' in target ? target.hostname : undefined;
  const items: MenuItem[] = workspace
    ? [
        { label: t('Open workspace'), action: () => actions.onSelectWorkspace(workspace) },
        { label: t('New session'), action: () => actions.onNew(workspace) },
        { label: t('New folder…'), action: () => actions.onCreateFolder({ server: node.server, path: node.path }) },
        { label: t('Refresh'), action: actions.onRefresh, disabled: actions.refreshing },
        { label: t('Open terminal'), action: () => actions.onTerminal(workspace) },
        {
          label: t('Open in New Window'),
          action: () => actions.onWindow({ kind: 'workspace', server: workspace.server, path: workspace.path }),
        },
        { label: t('Copy path'), action: () => copyTreeText(node.path, actions) },
        { label: t('Remove workspace…'), action: () => actions.onRemoveWorkspace(workspace), danger: true },
      ]
    : [
        {
          label: t('Open directory'),
          action: () => actions.onSelectDirectory({ server: node.server, path: node.path }),
        },
        { label: t('New folder…'), action: () => actions.onCreateFolder({ server: node.server, path: node.path }) },
        { label: t(expanded ? 'Collapse' : 'Expand'), action: () => toggle(node.key) },
        { label: t('Copy path'), action: () => copyTreeText(node.path, actions) },
      ];
  return (
    <div className="tree-node">
      <RowMenu items={items}>
        <div
          className={`tree-row ${workspace ? 'workspace-row' : 'directory-row'} ${current && !selection.selected ? 'selected' : ''}`}
          style={{ paddingLeft: 4 + (level - 1) * 14 }}
          data-node-key={node.key}
          data-workspace-path={workspace?.path}
          data-directory-path={workspace ? undefined : node.path}
        >
          <button
            className="tree-disclosure"
            aria-label={workspace ? t('Toggle workspace contents') : t('Toggle directory group')}
            aria-expanded={expanded}
            onClick={() => toggle(node.key)}
          >
            {expanded ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
          </button>
          <button
            className="tree-label"
            role="treeitem"
            aria-level={level}
            aria-expanded={expanded}
            aria-selected={Boolean(current && !selection.selected)}
            title={node.path}
            onKeyDown={(event) => {
              if (event.key === 'Enter' || event.key === ' ') {
                event.preventDefault();
                toggle(node.key, true);
                if (workspace) actions.onSelectWorkspace(workspace);
                else actions.onSelectDirectory({ server: node.server, path: node.path });
              }
            }}
            onDoubleClick={() => {
              toggle(node.key, true);
              if (workspace) actions.onSelectWorkspace(workspace);
              else actions.onSelectDirectory({ server: node.server, path: node.path });
            }}
          >
            <FolderIcon expanded={expanded} />
            <span className="path-name">{node.label}</span>
            {hostname && (
              <span className="workspace-host" title={t('Connected to {hostname}', { hostname })}>
                {hostname}
              </span>
            )}
          </button>
          <Menu label={t('More actions')} items={items} />
        </div>
      </RowMenu>
      {expanded && (
        <div role="group">
          {node.children.map((child) => (
            <WorkspaceNodes key={child.key} node={child} level={level + 1} {...tree} />
          ))}
          {workspace &&
            node.sessions.map((entry) => (
              <SessionRow key={entry.session.id} entry={entry} workspace={workspace} level={level + 1} {...tree} />
            ))}
          {workspace && !node.sessions.length && !searching && (
            <button
              className="new-session-row"
              style={{ marginLeft: 24 + level * 14 }}
              onClick={() => actions.onNew(workspace)}
            >
              {t('New session')}
            </button>
          )}
        </div>
      )}
    </div>
  );
}

function SessionRow({
  entry: { session },
  workspace,
  level,
  selection,
  actions,
}: TreeContext & { entry: CachedSession; workspace: Workspace; level: number }) {
  const { t } = useI18n();
  const chat = selection.chats[session.id];
  const pinned = selection.pinnedSessions.includes(session.id);
  const items: MenuItem[] = [
    { label: t('Open session'), action: () => actions.onSelectSession(workspace.server, session.id, workspace.path) },
    {
      label: t('Open in New Window'),
      action: () => actions.onWindow({ kind: 'session', id: session.id }),
      disabled: selection.openSessions.includes(session.id) || Boolean(chat && !chat.closed),
    },
    { label: t(pinned ? 'Unpin' : 'Pin'), action: () => actions.onSessionMenu(session.id, 'pin') },
    {
      label: t('Fork session'),
      action: () => actions.onSessionMenu(session.id, 'fork'),
      disabled: !chat || chat.closed,
    },
    { label: t('Export Markdown'), action: () => actions.onSessionMenu(session.id, 'export') },
    { label: t('Rename…'), action: () => actions.onSessionMenu(session.id, 'rename') },
    { label: t('Archive'), action: () => actions.onSessionMenu(session.id, 'archive') },
    {
      label: t('Close session'),
      action: () => actions.onSessionMenu(session.id, 'close'),
      disabled: !chat || chat.closed,
    },
    { label: t('Copy session ID'), action: () => copyTreeText(session.id, actions) },
  ];
  return (
    <div className="tree-node">
      <RowMenu items={items}>
        <div
          className={`tree-row session-row ${selection.selected === session.id ? 'selected' : ''}`}
          style={{ paddingLeft: 20 + (level - 1) * 14 }}
          data-session-id={session.id}
        >
          <button
            className="tree-label"
            role="treeitem"
            aria-level={level}
            aria-selected={selection.selected === session.id}
            title={session.title || session.id}
            onClick={() => actions.onSelectSession(workspace.server, session.id, workspace.path)}
          >
            {chat?.turn ? (
              <span className="pulse" />
            ) : chat?.questions.length ? (
              <Circle className="attention" size={12} fill="currentColor" />
            ) : (
              <MessageSquare size={13} />
            )}
            <span>{session.title || t('New conversation')}</span>
            {pinned && <Pin size={12} aria-label={t('Pinned session')} />}
            <LastActive timestamp={session.updated_at} />
          </button>
          <Menu label={t('More actions')} items={items} />
        </div>
      </RowMenu>
    </div>
  );
}
