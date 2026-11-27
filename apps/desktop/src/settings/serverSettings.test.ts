import { expect, test } from 'vitest';
import type { ConfigReport } from '../bridge/types';
import { serverSettingsChanges, type ServerSettings } from './serverSettings';

const current = {
  useProxy: true,
  proxy: 'http://https-proxy:7890',
  background: true,
  retryAttempts: '10',
  executionMode: 'sandboxed',
  envPreset: 'none',
  envPassthrough: '',
  remoteCodexPath: '',
  syncSkills: false,
  serviceDataDir: '',
  sessionSyncEnabled: false,
  sessionSyncDir: '',
} satisfies ServerSettings;
const saved: ConfigReport = {
  saved_revision: 4,
  applied_revision: 4,
  items: Object.entries({
    'proxy.mode': 'custom',
    'env.https_proxy': current.proxy,
    'env.http_proxy': 'http://http-proxy:8080',
    background: true,
    'reconnect.max_attempts': 10,
  }).map(([key, value]) => ({ key, value, application_state: 'applied' })),
};

test('editing retries leaves distinct proxy addresses and other settings untouched', () => {
  expect(serverSettingsChanges({ ...current, retryAttempts: '20' }, saved)).toEqual([['reconnect.max_attempts', '20']]);
  expect(serverSettingsChanges(current, saved)).toEqual([]);
});

test('explicit proxy changes still update the proxy settings', () => {
  expect(serverSettingsChanges({ ...current, useProxy: false }, saved)).toEqual([['proxy.mode', 'direct']]);
  expect(serverSettingsChanges({ ...current, proxy: 'http://new-proxy:7890' }, saved)).toEqual([
    ['proxy.mode', 'custom'],
    ['env.https_proxy', 'http://new-proxy:7890'],
    ['env.http_proxy', 'http://new-proxy:7890'],
  ]);
});

test('a remote Codex path can be set and reset to automatic', () => {
  const remoteCodexPath = '/shared/bin/codex';
  const setting: [string, string] = ['execution.codex_path', remoteCodexPath];
  expect(serverSettingsChanges({ ...current, remoteCodexPath }, saved)).toEqual([setting]);
  const configured: ConfigReport = {
    ...saved,
    items: [...saved.items, { key: setting[0], value: setting[1], application_state: 'new_sessions' }],
  };
  expect(serverSettingsChanges({ ...current, remoteCodexPath }, configured)).toEqual([]);
  expect(serverSettingsChanges(current, configured)).toEqual([['execution.codex_path', 'auto']]);
});

test('local Skill sync is opt-in and can be turned off', () => {
  expect(serverSettingsChanges(current, saved)).toEqual([]);
  expect(serverSettingsChanges({ ...current, syncSkills: true }, saved)).toEqual([['skills.sync', 'true']]);
  const enabled: ConfigReport = {
    ...saved,
    items: [...saved.items, { key: 'skills.sync', value: true, application_state: 'new_sessions' }],
  };
  expect(serverSettingsChanges(current, enabled)).toEqual([['skills.sync', 'false']]);
});

test('execution mode and HPC environment settings can be saved and reset', () => {
  const hpc = {
    ...current,
    executionMode: 'unrestricted',
    envPreset: 'hpc',
    envPassthrough: 'SITE_CONFIG, EXPERIMENT_*',
  } satisfies ServerSettings;
  const updates = [
    ['execution.mode', 'unrestricted'],
    ['execution.env_preset', 'hpc'],
    ['execution.env_passthrough', 'SITE_CONFIG, EXPERIMENT_*'],
  ];
  expect(serverSettingsChanges(hpc, saved)).toEqual(updates);
  expect(serverSettingsChanges(hpc, null)).toEqual(expect.arrayContaining(updates));
  const configured: ConfigReport = {
    ...saved,
    items: [...saved.items, ...updates.map(([key, value]) => ({ key, value, application_state: 'new_sessions' }))],
  };
  expect(serverSettingsChanges(hpc, configured)).toEqual([]);
  expect(serverSettingsChanges(current, configured)).toEqual([
    ['execution.mode', 'sandboxed'],
    ['execution.env_preset', 'none'],
    ['execution.env_passthrough', ''],
  ]);
});
