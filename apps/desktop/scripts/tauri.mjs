import { spawn } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const desktop = new URL('../', import.meta.url);
const cli = fileURLToPath(new URL('node_modules/@tauri-apps/cli/tauri.js', desktop));
const args = process.argv.slice(2);
const env = { ...process.env };

if (args[0] === 'dev') {
  const dev = new URL('../../.artifacts/dev/', desktop);
  const profile = new URL('profile/', dev);
  const ssh = new URL('.ssh/', profile);
  const frontend = new URL('frontend/', profile);
  mkdirSync(ssh, { recursive: true, mode: 0o700 });
  mkdirSync(frontend, { recursive: true, mode: 0o700 });
  try {
    writeFileSync(new URL('config', ssh), '', { flag: 'wx', mode: 0o600 });
  } catch (error) {
    if (error.code !== 'EEXIST') throw error;
  }

  for (const key of Object.keys(env)) {
    if (key.startsWith('VITE_')) delete env[key];
  }
  for (const key of [
    'SSH_AUTH_SOCK',
    'SSH_AGENT_PID',
    'OPENAI_API_KEY',
    'OPENAI_BASE_URL',
    'CODEX_API_KEY',
    'CODEX_BASE_URL',
  ]) {
    delete env[key];
  }
  env.CARGO_TARGET_DIR = fileURLToPath(new URL('cargo', dev));
  env.REMOTE_CODEX_DATA_DIR = fileURLToPath(new URL('state', profile));
  env.REMOTE_CODEX_DESKTOP_STATE_DIR = fileURLToPath(new URL('preferences', profile));
  env.CODEX_HOME = fileURLToPath(new URL('codex', profile));
  env.REMOTE_CODEX_SSH_HOME = fileURLToPath(profile);
  env.REMOTE_CODEX_DEV_ENV_DIR = fileURLToPath(frontend);
  env.VITE_REMOTE_CODEX_DEV = '1';

  const config = fileURLToPath(new URL('src-tauri/tauri.dev.conf.json', desktop));
  const separator = args.indexOf('--');
  args.splice(separator === -1 ? args.length : separator, 0, '--config', config);
}

const child = spawn(process.execPath, [cli, ...args], { cwd: desktop, env, stdio: 'inherit' });
child.once('error', (error) => {
  console.error(error);
  process.exitCode = 1;
});
child.once('exit', (code) => {
  process.exitCode = code ?? 1;
});
