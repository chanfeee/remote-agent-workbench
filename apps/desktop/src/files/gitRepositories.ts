import type { Server } from '../bridge/types';

const profileScope = import.meta.env?.DEV ? import.meta.env.VITE_REMOTE_CODEX_DEV_PROFILE_SCOPE : undefined;
export const legacyGitRepositoryKey = 'git-sidebar-repository';

function choicesKey(scope?: string) {
  const key = 'git-sidebar-repositories-v2';
  return scope ? `${key}:${scope}` : key;
}

export const gitRepositoryChoicesKey = choicesKey(profileScope);

interface RepositoryChoice {
  originServerId: string | null;
  serverId: string;
  endpoint: string;
  path: string;
}

export type RepositoryChoices = Record<string, RepositoryChoice>;

export function gitEndpointKey({ endpoint: { host, user, port } }: Server) {
  return JSON.stringify([host, user, port]);
}

export function gitOriginKey(server: Server | undefined, path: string | undefined) {
  return JSON.stringify(server ? [server.id, gitEndpointKey(server), path] : []);
}

function storedValue(storage: Pick<Storage, 'getItem'>, key: string): unknown {
  try {
    return JSON.parse(storage.getItem(key) ?? 'null');
  } catch {
    return null;
  }
}

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function absolutePath(value: unknown): value is string {
  return typeof value === 'string' && value.startsWith('/') && !value.includes('\0');
}

export function readGitRepositories(
  storage: Pick<Storage, 'getItem'>,
  fallback: RepositoryChoices = {},
  scope = profileScope,
): RepositoryChoices {
  let value: unknown;
  try {
    value = JSON.parse(storage.getItem(choicesKey(scope)) ?? 'null');
  } catch {
    return fallback;
  }
  if (!record(value)) return {};
  const choices: [string, RepositoryChoice][] = [];
  for (const [scope, choice] of Object.entries(value)) {
    if (!record(choice)) continue;
    const { originServerId, serverId, endpoint, path } = choice;
    if (
      (originServerId === null || typeof originServerId === 'string') &&
      typeof serverId === 'string' &&
      typeof endpoint === 'string' &&
      absolutePath(path)
    )
      choices.push([scope, { originServerId, serverId, endpoint, path }]);
  }
  return Object.fromEntries(choices);
}

export function writeGitRepositories(
  storage: Pick<Storage, 'setItem' | 'removeItem'>,
  choices: RepositoryChoices,
  replaceLegacy = false,
  scope = profileScope,
) {
  try {
    storage.setItem(choicesKey(scope), JSON.stringify(choices));
    if (replaceLegacy && !scope) storage.removeItem(legacyGitRepositoryKey);
  } catch {
    // The choice still works for the current window if persistence is unavailable.
  }
}

export function readLegacyGitRepository(storage: Pick<Storage, 'getItem'>, servers: Server[], scope = profileScope) {
  // Legacy choices predate profile isolation and can only be confirmed under the default profile.
  if (scope) return null;
  const value = storedValue(storage, legacyGitRepositoryKey);
  if (!record(value) || !absolutePath(value.path)) return null;
  const server = servers.find((server) => server.name === value.server);
  return server ? { server, path: value.path } : null;
}

export function gitRepositoryChoice(origin: Server | undefined, server: Server, path: string): RepositoryChoice {
  return { originServerId: origin?.id ?? null, serverId: server.id, endpoint: gitEndpointKey(server), path };
}

export function resolveGitRepository(choice: RepositoryChoice | undefined, servers: Server[]) {
  if (!choice) return null;
  const server = servers.find((server) => server.id === choice.serverId && gitEndpointKey(server) === choice.endpoint);
  return server ? { server, path: choice.path } : null;
}

export function forgetGitRepositoryServer(choices: RepositoryChoices, serverId: string): RepositoryChoices {
  return Object.fromEntries(
    Object.entries(choices).filter(([, choice]) => choice.originServerId !== serverId && choice.serverId !== serverId),
  );
}
