import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const root = new URL('../../../', import.meta.url);
const tauriConfig = new URL('../src-tauri/tauri.e2e.conf.json', import.meta.url);
const target = fileURLToPath(new URL('.artifacts/test/desktop-e2e/cargo', root));
const { REMOTE_CODEX_RELEASE: _, ...env } = process.env;
const result = spawnSync(
  'cargo',
  ['build', '-p', 'remote-codex-desktop', '--locked', '--features', 'e2e,custom-protocol', '--target-dir', target],
  {
    cwd: root,
    env: { ...env, TAURI_CONFIG: readFileSync(tauriConfig, 'utf8') },
    stdio: 'inherit',
  },
);
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
if (process.exitCode === 0 && process.platform === 'darwin') {
  const service = spawnSync('cargo', ['build', '-p', 'remote-codex-server', '--locked', '--target-dir', target], {
    cwd: root,
    env,
    stdio: 'inherit',
  });
  if (service.error) throw service.error;
  process.exitCode = service.status ?? 1;

  if (process.exitCode === 0 && env.REMOTE_CODEX_E2E_SHELL_DIFFS === '1') {
    const fixture = spawnSync(
      'cargo',
      ['build', '-p', 'remote-codex-test-support', '--bin', 'desktop-fixture', '--locked', '--target-dir', target],
      { cwd: root, env, stdio: 'inherit' },
    );
    if (fixture.error) throw fixture.error;
    process.exitCode = fixture.status ?? 1;
  }
}
