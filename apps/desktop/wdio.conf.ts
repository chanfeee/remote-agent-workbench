import path from 'node:path';
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';
import { browser } from '@wdio/globals';
import { artifactPath } from './tests/e2e-artifacts';
import { invokeWindow } from './tests/invoke';

const e2eDir = fileURLToPath(new URL('../../.artifacts/test/desktop-e2e/', import.meta.url));
const runs = path.join(e2eDir, 'runs');
fs.mkdirSync(runs, { recursive: true });
const run = process.env.REMOTE_CODEX_E2E_RUN ?? fs.mkdtempSync(path.join(runs, 'run-'));
process.env.REMOTE_CODEX_E2E_RUN = run;
const root = fs.realpathSync(process.env.REMOTE_CODEX_E2E_ROOT ?? run);
for (const directory of [fs.realpathSync(run), root]) {
  const relative = path.relative(fs.realpathSync(e2eDir), directory);
  if (!relative || relative.startsWith('..') || path.isAbsolute(relative)) {
    throw new Error('Desktop E2E state must use a dedicated directory inside .artifacts/test/desktop-e2e.');
  }
}
process.env.REMOTE_CODEX_E2E_ROOT = root;
if (process.env.REMOTE_CODEX_E2E_COMPOSER === '1') {
  const directory = path.join(run, 'composer-host');
  fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
  const executable = path.join(directory, 'composer-host.py');
  fs.copyFileSync(fileURLToPath(new URL('./tests/fixtures/composer-host.py', import.meta.url)), executable);
  fs.chmodSync(executable, 0o700);
  fs.writeFileSync(path.join(directory, '.fixture'), 'Synthetic desktop host');
  process.env.RAW_COMPOSER_HOST = executable;
} else {
  delete process.env.RAW_COMPOSER_HOST;
}

const artifacts = path.join(run, 'reports');
fs.mkdirSync(artifacts, { recursive: true });
process.env.REMOTE_CODEX_E2E_ARTIFACTS = artifacts;
process.env.REMOTE_CODEX_DATA_DIR = path.join(root, 'state');
const preferences = path.join(root, 'preferences');
process.env.REMOTE_CODEX_DESKTOP_STATE_DIR = preferences;
process.env.CODEX_HOME = path.join(root, 'codex');
process.env.REMOTE_CODEX_SSH_HOME = path.join(run, 'ssh-profile');
const sshConfig = path.join(process.env.REMOTE_CODEX_SSH_HOME, '.ssh', 'config');
fs.mkdirSync(path.dirname(sshConfig), { recursive: true, mode: 0o700 });
if (!fs.existsSync(sshConfig)) fs.writeFileSync(sshConfig, '', { mode: 0o600 });
export const config = {
  runner: 'local',
  framework: 'mocha',
  reporters: ['spec'],
  maxInstances: 1,
  specs: process.env.REMOTE_CODEX_PERFORMANCE
    ? ['./tests/performance.e2e.ts']
    : [
        './tests/desktop.e2e.ts',
        './tests/controls.e2e.ts',
        ...(process.platform === 'darwin' ? ['./tests/native-io.e2e.ts'] : []),
        ...(process.env.REMOTE_CODEX_E2E_TARGET ? ['./tests/workspace.e2e.ts'] : []),
      ],
  logLevel: 'warn',
  outputDir: artifacts,
  services: [
    [
      '@wdio/tauri-service',
      {
        appBinaryPath: path.join(
          e2eDir,
          'cargo',
          'debug',
          `remote-codex-desktop${process.platform === 'win32' ? '.exe' : ''}`,
        ),
        driverProvider: 'embedded',
        captureBackendLogs: true,
      },
    ],
  ],
  capabilities: [{ browserName: 'tauri' }],
  waitforTimeout: 15000,
  connectionRetryTimeout: 30000,
  connectionRetryCount: 0,
  mochaOpts: { timeout: 45000 },
  onPrepare: () => {
    // The specs use English labels even when WKWebView inherits a different system language.
    fs.mkdirSync(preferences, { recursive: true });
    const file = path.join(preferences, 'app-preferences.json');
    if (!fs.existsSync(file)) fs.writeFileSync(file, JSON.stringify({ language: 'en' }));
  },
  beforeTest: async () => {
    if (process.platform !== 'darwin') return;
    // WebDriver selects a WebView without necessarily bringing its native window forward.
    const label = await browser.getWindowHandle();
    await invokeWindow(label, 'plugin:window|set_focus', { label });
    await browser.waitUntil(() => browser.execute(() => !document.hidden));
  },
  afterTest: async (test: { title: string }, _context: unknown, result: { passed: boolean }) => {
    if (result.passed) return;
    const name = test.title.replace(/[^a-z0-9]+/gi, '-').slice(0, 80);
    await browser.saveScreenshot(artifactPath(`failure-${name}.png`));
  },
};
