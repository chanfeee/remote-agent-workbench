import type { ConfigReport } from '../bridge/types';

export interface ServerSettings {
  useProxy: boolean;
  proxy: string;
  background: boolean;
  retryAttempts: string;
  executionMode: 'sandboxed' | 'unrestricted';
  envPreset: 'none' | 'hpc';
  envPassthrough: string;
  remoteCodexPath: string;
  syncSkills: boolean;
  serviceDataDir: string;
  sessionSyncEnabled: boolean;
  sessionSyncDir: string;
}

export function serverSettingsChanges(current: ServerSettings, saved: ConfigReport | null): [string, string][] {
  const value = (key: string) => saved?.items.find((item) => item.key === key)?.value;
  const changes: [string, string][] = [];
  if (
    !saved ||
    current.useProxy !== (value('proxy.mode') === 'custom') ||
    (current.useProxy && current.proxy !== String(value('env.https_proxy') ?? ''))
  ) {
    changes.push(['proxy.mode', current.useProxy ? 'custom' : 'direct']);
    if (current.useProxy) changes.push(['env.https_proxy', current.proxy], ['env.http_proxy', current.proxy]);
  }
  if (!saved || current.background !== (value('background') !== false)) {
    changes.push(['background', String(current.background)]);
  }
  if (!saved || current.retryAttempts !== String(value('reconnect.max_attempts') ?? 10)) {
    changes.push(['reconnect.max_attempts', current.retryAttempts]);
  }
  if (current.executionMode !== (value('execution.mode') ?? 'sandboxed')) {
    changes.push(['execution.mode', current.executionMode]);
  }
  if (current.envPreset !== (value('execution.env_preset') ?? 'none')) {
    changes.push(['execution.env_preset', current.envPreset]);
  }
  if (current.envPassthrough !== (value('execution.env_passthrough') ?? '')) {
    changes.push(['execution.env_passthrough', current.envPassthrough]);
  }
  const remoteCodex = current.remoteCodexPath || 'auto';
  if (remoteCodex !== (value('execution.codex_path') ?? 'auto')) {
    changes.push(['execution.codex_path', remoteCodex]);
  }
  if (current.syncSkills !== (value('skills.sync') === true)) {
    changes.push(['skills.sync', String(current.syncSkills)]);
  }
  const dataDir = current.serviceDataDir || 'auto';
  if (dataDir !== (value('service.data_dir') ?? 'auto')) {
    changes.push(['service.data_dir', dataDir]);
  }
  if (current.sessionSyncEnabled !== (value('session_sync.enabled') === true)) {
    changes.push(['session_sync.enabled', String(current.sessionSyncEnabled)]);
  }
  const syncDir = current.sessionSyncDir.trim() || 'auto';
  if (syncDir !== (value('session_sync.dir') ?? 'auto')) {
    changes.push(['session_sync.dir', syncDir]);
  }
  return changes;
}
