import path from 'node:path';

export function artifactPath(name: string): string {
  const directory = process.env.REMOTE_CODEX_E2E_ARTIFACTS;
  if (!directory) throw new Error('Desktop E2E artifact directory was not initialized by WebdriverIO.');
  return path.join(directory, name);
}
