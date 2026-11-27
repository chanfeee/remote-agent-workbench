import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const desktop = new URL('../', import.meta.url);
const [action, ...args] = process.argv.slice(2);
const install = action === 'install';
const cli = new URL(install ? 'node_modules/playwright/cli.js' : 'node_modules/vitest/vitest.mjs', desktop);
const options = install
  ? ['install', '--only-shell', 'chromium', ...args]
  : ['run', '--config', 'vitest.browser.config.ts', ...args];
const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith('VITE_')));
env.PLAYWRIGHT_BROWSERS_PATH = fileURLToPath(new URL('../../.artifacts/test/desktop-browser/browsers', desktop));
const result = spawnSync(process.execPath, [fileURLToPath(cli), ...options], { cwd: desktop, env, stdio: 'inherit' });
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
