import { currentLocale, t, translate, type Message } from '../i18n';
import type { Environment, Progress } from '../bridge/types';

const stages: Partial<Record<string, Message>> = {
  connect_ssh: 'Connecting to SSH',
  inspect_host: 'Checking remote host',
  inspect_runtime: 'Checking execution runtime',
  inspect_cache: 'Checking download cache',
  use_cached_package: 'Using cached package',
  download: 'Downloading execution runtime',
  verify_download: 'Verifying download',
  upload: 'Uploading execution runtime',
  verify_install: 'Verifying installation',
  prepared: 'Environment prepared',
  install_service: 'Installing execution service',
  start_service: 'Starting execution service',
  use_running_service: 'Using running service',
  synchronize: 'Synchronizing server settings',
  start_local_codex: 'Starting local Codex',
  connect_execution: 'Connecting execution environment',
  prepare_skills: 'Preparing enabled Skills',
  open_local_session: 'Opening local session and MCP servers',
};

export function operationStatus(event: Progress): { label: string; percent: number | null } {
  if (event.type === 'stage') {
    const stage = stages[event.data];
    return { label: stage ? t(stage) : event.data, percent: null };
  }
  const { kind, total_bytes: total, transferred_bytes: transferred } = event.data;
  const label = kind === 'preview' ? t('Loading preview') : kind === 'upload' ? t('Uploading') : t('Downloading');
  const percent = total && total > 0 ? Math.min(100, Math.round((transferred / total) * 100)) : null;
  const size = `${(transferred / 1048576).toFixed(1)}${total && total > 0 ? ` / ${(total / 1048576).toFixed(1)}` : ''} MiB`;
  return {
    label: `${label} · ${size}${percent === null ? '' : ` · ${percent}%`}`,
    percent,
  };
}

export interface Status {
  label: string;
  detail?: string;
  tone: 'idle' | 'busy' | 'online' | 'attention';
}

export function errorStatus(message: string): Status {
  const label = translate(currentLocale(), message);
  return { label, detail: label, tone: 'attention' };
}

export function contextStatus(input: {
  ready: boolean;
  busy: boolean;
  workspace: boolean;
  serverFiles?: boolean;
  appError: string;
  fileError: string;
  closed?: boolean;
  environment?: Environment;
}): Status {
  const environment = input.environment;
  if (environment?.status === 'action_required')
    return environment.message
      ? errorStatus(environment.message)
      : { label: t('Connection requires attention'), tone: 'attention' };
  if (input.fileError) return errorStatus(input.fileError);
  if (input.busy) return { label: t('Connecting…'), tone: 'busy' };
  if (input.appError && (!environment || input.closed || environment.status === 'closed'))
    return errorStatus(input.appError);
  if (!input.ready) return { label: t('Starting…'), tone: 'busy' };
  if (input.closed) return { label: t('Session closed'), tone: 'idle' };
  switch (environment?.status) {
    case 'ready':
      return { label: t('Ready'), tone: 'online' };
    case 'reconnecting':
      return {
        label: t(
          environment.retry_in_ms > 0
            ? 'Reconnecting to remote execution environment · attempt {attempt}/{max} · retry in {seconds}s'
            : 'Reconnecting to remote execution environment · attempt {attempt}/{max}',
          {
            attempt: environment.attempt,
            max: environment.max_attempts,
            seconds: Math.ceil(environment.retry_in_ms / 1000),
          },
        ),
        tone: 'busy',
      };
    case 'recovering':
      return { label: t('Restoring execution environment…'), tone: 'busy' };
    case 'disconnected':
      return { label: t('Manually disconnected'), tone: 'idle' };
    case 'closed':
      return { label: t('Disconnected'), tone: 'idle' };
    default:
      return {
        label: t(
          input.workspace ? 'Workspace open' : input.serverFiles ? 'Server files open' : 'No workspace selected',
        ),
        tone: 'idle',
      };
  }
}
