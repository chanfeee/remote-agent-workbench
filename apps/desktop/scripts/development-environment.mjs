import { resolve } from 'node:path';

export function developmentEnvironment(source) {
  const env = { ...source };

  for (const key of Object.keys(env)) {
    if (key.startsWith('VITE_')) delete env[key];
  }

  for (const key of ['OPENAI_API_KEY', 'OPENAI_BASE_URL', 'CODEX_API_KEY', 'CODEX_BASE_URL']) {
    delete env[key];
  }

  return env;
}

export function developmentProfileDirectory(source, defaultDirectory) {
  return source.REMOTE_CODEX_DEV_PROFILE_DIR ? resolve(source.REMOTE_CODEX_DEV_PROFILE_DIR) : defaultDirectory;
}
