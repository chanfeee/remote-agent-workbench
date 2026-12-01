import assert from 'node:assert/strict';
import test from 'node:test';
import {
  forgetGitRepositoryServer,
  gitOriginKey,
  gitRepositoryChoice,
  gitRepositoryChoicesKey,
  legacyGitRepositoryKey,
  readGitRepositories,
  readLegacyGitRepository,
  resolveGitRepository,
  writeGitRepositories,
} from '../src/files/gitRepositories.ts';

const origin = { id: 'origin-id', name: 'origin', endpoint: { host: 'first.invalid', user: 'dev', port: 22 } };
const other = { id: 'other-id', name: 'other', endpoint: { host: 'second.invalid', user: 'dev', port: 22 } };
const path = '/projects/demo';

function storage() {
  const values = new Map();
  return {
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => values.set(key, value),
    removeItem: (key) => values.delete(key),
  };
}

test('remembered repositories distinguish origin directory, server identity, and SSH endpoint', () => {
  const saved = storage();
  const scope = gitOriginKey(origin, path);
  const otherScope = gitOriginKey(other, path);
  assert.notEqual(scope, otherScope);
  assert.notEqual(scope, gitOriginKey(origin, '/another/project'));
  assert.notEqual(scope, gitOriginKey(undefined, undefined));
  const preferences = {
    [scope]: gitRepositoryChoice(origin, other, path),
    [otherScope]: gitRepositoryChoice(other, origin, path),
  };
  writeGitRepositories(saved, preferences);
  const choices = readGitRepositories(saved);
  assert.deepEqual(resolveGitRepository(choices[scope], [origin, other]), { server: other, path });
  assert.deepEqual(resolveGitRepository(choices[otherScope], [origin, other]), { server: origin, path });

  const renamed = { ...other, name: 'renamed' };
  assert.deepEqual(resolveGitRepository(choices[scope], [origin, renamed]), { server: renamed, path });
  const replacement = { ...other, id: 'replacement' };
  const newUser = { ...other, endpoint: { ...other.endpoint, user: 'someone-else' } };
  assert.equal(resolveGitRepository(choices[scope], [origin, replacement]), null);
  assert.equal(resolveGitRepository(choices[scope], [origin, newUser]), null);
  assert.notEqual(otherScope, gitOriginKey(newUser, path));
  assert.deepEqual(forgetGitRepositoryServer(choices, other.id), {});
});

test('legacy paths are offered separately and removed when a bound choice is saved', () => {
  const saved = storage();
  saved.setItem(legacyGitRepositoryKey, JSON.stringify({ server: other.name, path }));
  assert.deepEqual(readGitRepositories(saved), {});
  assert.deepEqual(readLegacyGitRepository(saved, [origin, other]), { server: other, path });
  assert.equal(readLegacyGitRepository(saved, [origin]), null);
  writeGitRepositories(saved, { [gitOriginKey(origin, path)]: gitRepositoryChoice(origin, other, path) }, true);
  assert.equal(saved.getItem(legacyGitRepositoryKey), null);

  saved.setItem(gitRepositoryChoicesKey, '{"malformed":{"serverId":"other-id","path":"relative"}}');
  saved.setItem(legacyGitRepositoryKey, JSON.stringify({ server: other.name, path: 'relative' }));
  assert.deepEqual(readGitRepositories(saved), {});
  assert.equal(readLegacyGitRepository(saved, [other]), null);
});
