export type HostMode = 'cloud' | 'local' | 'chat';
export type HostCommandName = HostMode | 'cloud-environment' | 'pet';
export interface HostTarget {
  id: string;
  name: string;
}
export interface HostCatalog {
  commands: HostCommandName[];
  environments: HostTarget[];
  projects: HostTarget[];
}
export type HostAction =
  | { action: 'open'; mode: HostMode; target?: string }
  | { action: 'send'; chat: string; text: string }
  | { action: 'close'; chat: string }
  | { action: 'pet' };
export interface HostResult {
  chat?: string;
  text?: string;
  awake?: boolean;
}
