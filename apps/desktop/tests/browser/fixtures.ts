import type { Entry, Server } from '../../src/bridge/types';

export const server: Server = {
  id: 'fixture-server',
  name: 'fixture',
  endpoint: { host: 'fixture.invalid', user: 'tester', port: 22 },
};

export function entry(path: string, directory = true, symlink = false): Entry {
  return { path, name: path.split('/').at(-1) ?? '', directory, symlink, size: 0 };
}

export const fixturesCatalog: import('../../src/bridge/types').Catalog = {
  servers: [],
  workspaces: [],
  sessions: [],
  live: [],
  open_session_ids: [],
};
