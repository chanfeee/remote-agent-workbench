import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import { developmentEnvironment, developmentProfileDirectory } from './development-environment.mjs';

describe('developmentEnvironment', () => {
  it('keeps terminal SSH and Kerberos authentication available', () => {
    const env = developmentEnvironment({
      HOME: '/Users/fixture',
      SSH_AUTH_SOCK: '/tmp/ssh-agent.sock',
      SSH_AGENT_PID: '1234',
      KRB5CCNAME: 'API:ticket-cache',
      KRB5_CONFIG: '/etc/krb5.conf',
      REMOTE_CODEX_SSH_HOME: '/tmp/isolated-ssh-profile',
    });

    expect(env).toMatchObject({
      HOME: '/Users/fixture',
      SSH_AUTH_SOCK: '/tmp/ssh-agent.sock',
      SSH_AGENT_PID: '1234',
      KRB5CCNAME: 'API:ticket-cache',
      KRB5_CONFIG: '/etc/krb5.conf',
    });
    expect(env.REMOTE_CODEX_SSH_HOME).toBe('/tmp/isolated-ssh-profile');
    expect(developmentEnvironment({}).REMOTE_CODEX_SSH_HOME).toBeUndefined();
  });

  it('continues to remove frontend and API credentials from the dev app', () => {
    const source = {
      VITE_BACKEND_URL: 'http://localhost:8000',
      OPENAI_API_KEY: 'test-only',
      OPENAI_BASE_URL: 'http://localhost:8001',
      CODEX_API_KEY: 'test-only',
      CODEX_BASE_URL: 'http://localhost:8002',
      PATH: '/usr/bin',
    };

    expect(developmentEnvironment(source)).toEqual({ PATH: '/usr/bin' });
    expect(source.OPENAI_API_KEY).toBe('test-only');
  });

  it('uses a caller-provided isolated profile when requested', () => {
    const fallback = resolve('default-profile');
    expect(developmentProfileDirectory({}, fallback)).toBe(fallback);
    expect(developmentProfileDirectory({ REMOTE_CODEX_DEV_PROFILE_DIR: 'fixture' }, fallback)).toBe(resolve('fixture'));
  });
});
