import { spawn } from 'node:child_process';
import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { developmentEnvironment, developmentProfileDirectory } from './development-environment.mjs';

const desktop = new URL('../', import.meta.url);
const cli = fileURLToPath(new URL('node_modules/@tauri-apps/cli/tauri.js', desktop));
const args = process.argv.slice(2);
let env = { ...process.env };

if (args[0] === 'dev') {
  const dev = new URL('../../.artifacts/dev/', desktop);
  const profile = developmentProfileDirectory(env, fileURLToPath(new URL('profile/', dev)));
  const frontend = join(profile, 'frontend');
  mkdirSync(frontend, { recursive: true, mode: 0o700 });

  env = developmentEnvironment(env);
  delete env.REMOTE_CODEX_DEV_PROFILE_DIR;
  env.CARGO_TARGET_DIR = fileURLToPath(new URL('cargo', dev));
  env.REMOTE_CODEX_DATA_DIR = join(profile, 'state');
  env.REMOTE_CODEX_DESKTOP_STATE_DIR = join(profile, 'preferences');
  env.CODEX_HOME = join(profile, 'codex');
  env.REMOTE_CODEX_DEV_ENV_DIR = frontend;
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
