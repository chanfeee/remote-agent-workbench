import type { WorkspaceTarget } from '../bridge/files';

export type NavigationLocation =
  | { kind: 'home' }
  | { kind: 'server'; serverId: string }
  | { kind: 'directory'; target: WorkspaceTarget }
  | { kind: 'workspace'; target: WorkspaceTarget }
  | { kind: 'draft'; key: string; target: WorkspaceTarget }
  | { kind: 'session'; id: string; target: WorkspaceTarget };
export function locationTarget(location: NavigationLocation): WorkspaceTarget | null {
  return 'target' in location ? location.target : null;
}
