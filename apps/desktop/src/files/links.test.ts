import { expect, it } from 'vitest';
import {
  conversationFileTarget,
  conversationLinkHref,
  fileLinkPath,
  linkKind,
  remoteFileTarget,
  workspaceFilePath,
} from './links';

const workspace = '/home/fixture/project';

it('removes source locations from conversation references before reading the file', () => {
  for (const href of [
    `${workspace}/decision.md:12`,
    `tauri://localhost${workspace}/decision.md:12:3`,
    `http://tauri.localhost${workspace}/decision.md:12:3`,
    'decision.md:12-14',
    './decision.md:12:3-14:6',
    'decision.md#L12',
  ]) {
    expect(linkKind(conversationLinkHref(href))).toBe('file');
    expect(conversationFileTarget(href, workspace)).toEqual({ root: workspace, path: 'decision.md', external: false });
  }
  expect(conversationFileTarget('notes/meeting%3A12.md:8', workspace).path).toBe('notes/meeting:12.md');
  expect(conversationFileTarget('notes/meeting%3A12', workspace).path).toBe('notes/meeting:12');
  expect(workspaceFilePath('notes/meeting:12', workspace)).toBe('notes/meeting:12');
  expect(() => conversationFileTarget('javascript:42', workspace)).toThrow();
});

it('roots external targets at their parent directory and decodes each path once', () => {
  const external = { root: '/home/fixture', path: 'private.md', external: true };
  expect(conversationFileTarget('../private.md:42', workspace)).toEqual(external);
  expect(conversationFileTarget('/home/fixture/private.md', workspace)).toEqual(external);
  expect(() => remoteFileTarget('tauri://localhost%2fprivate.md', workspace)).toThrow('supported remote file link');
  expect(remoteFileTarget('tauri://localhost/home/fixture/%2e%2e%2Ffixture/private.md', workspace)).toEqual(external);
  expect(remoteFileTarget('../../private.md', workspace, `${workspace}/notes`)).toEqual(external);
  expect(remoteFileTarget('../../../../root%252Fname.md', workspace)).toEqual({
    root: '/',
    path: 'root%2Fname.md',
    external: true,
  });
});

it('rejects links that identify directories', () => {
  expect(() => conversationFileTarget('/', workspace)).toThrow('This link points to a directory, not a file.');
  expect(() => conversationFileTarget('.', workspace)).toThrow(
    'This link points to the workspace directory, not a file.',
  );
  expect(() => remoteFileTarget('../reports/', workspace)).toThrow('This link points to a directory, not a file.');
});
it('resolves conversation file links against the remote workspace', () => {
  for (const href of [
    '/home/fixture/project/decision.md',
    'tauri://localhost/home/fixture/project/decision.md',
    'http://tauri.localhost/home/fixture/project/decision.md',
    'https://tauri.localhost/home/fixture/project/decision.md',
    './decision.md',
    'sub/../decision.md',
    'decision.md#section',
  ]) {
    expect(linkKind(href)).toBe('file');
    expect(workspaceFilePath(href, workspace)).toBe('decision.md');
  }
  expect(workspaceFilePath('notes/%E4%B8%AD%E6%96%87%20report.md', workspace)).toBe('notes/中文 report.md');
  expect(workspaceFilePath('notes/100%25%23result.md', workspace)).toBe('notes/100%#result.md');
  expect(workspaceFilePath('%252e%252e/report.md', workspace)).toBe('%2e%2e/report.md');
  expect(workspaceFilePath('/notes.md', '/')).toBe('notes.md');
});

it('rejects escaped roots, malformed paths and non-file protocols before reading files', () => {
  for (const href of [
    '../private.md',
    '%2e%2e/private.md',
    '%2Fetc/passwd',
    '/home/fixture/project-other/private.md',
    'tauri://localhost/etc/passwd',
    '.',
    workspace,
    '%ZZ',
    'file%00.md',
    'file%5Cname.md',
    'file:///etc/passwd',
    'javascript:alert(1)',
    'data:text/html,secret',
    'tauri://other/home/fixture/project/report.md',
    'tauri://user@localhost/home/fixture/project/report.md',
    '//example.com/report.md',
    '#section',
  ])
    expect(() => workspaceFilePath(href, workspace), href).toThrow();
  expect(linkKind('https://example.com/report.md')).toBe('web');
  expect(linkKind('http://localhost/report.md')).toBe('web');
  expect(linkKind('http://tauri.localhost.example.com/report.md')).toBe('web');
});

it('copies decoded paths without the WebView origin or link metadata', () => {
  expect(fileLinkPath('tauri://localhost/aifs/user/home/foo.rs:12:3?view=source#L12', true)).toBe(
    '/aifs/user/home/foo.rs',
  );
  expect(fileLinkPath('http://tauri.localhost/aifs/user/home/foo.rs:12:3', true)).toBe('/aifs/user/home/foo.rs');
  expect(fileLinkPath('https://tauri.localhost/notes/#heading')).toBe('/notes/');
  expect(fileLinkPath('notes/%E4%B8%AD%E6%96%87%20report.md#section')).toBe('notes/中文 report.md');
  expect(fileLinkPath('notes/report%23draft%3F.md:12?view=source')).toBe('notes/report#draft?.md:12');
  expect(fileLinkPath('notes/report%3A12:8-10', true)).toBe('notes/report:12');
});

it('preserves a literal file name that consists only of a source location', () => {
  expect(fileLinkPath(':12', true)).toBe(':12');
  expect(conversationFileTarget(':12', workspace).path).toBe(':12');
});

it.each(['tauri://other/project/note.md', 'tauri://user@localhost/project/note.md', 'https://example.com/report.md'])(
  'rejects non-file URLs passed directly to fileLinkPath (%s)',
  (href) => {
    expect(() => fileLinkPath(href)).toThrow('This is not a supported remote file link.');
  },
);

it.each([
  'file:///etc/passwd',
  'javascript:alert(1)',
  'data:text/plain,message',
  'tauri://other/project/note.md',
  '//example.invalid/note.md',
  '#heading',
  'bad%ZZ.md',
  'bad%E0%A4.md',
  'bad.md#%ZZ',
  'bad\\name.md',
  'bad%5cname.md',
  'bad\u007fname.md',
  'bad%00.md',
  'https://example.invalid/bad%ZZ',
])('rejects unsupported links (%s)', (href) => {
  expect(linkKind(href)).toBe('unsupported');
  expect(() => conversationFileTarget(href, workspace)).toThrow();
  expect(() => remoteFileTarget(href, workspace)).toThrow();
});
