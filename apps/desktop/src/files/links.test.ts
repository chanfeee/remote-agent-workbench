import { expect, it } from 'vitest';
import { conversationFilePath, conversationLinkHref, linkKind, workspaceFilePath } from './links';

const workspace = '/home/fixture/project';

it('removes source locations from conversation references before reading the file', () => {
  for (const href of [
    `${workspace}/decision.md:12`,
    `tauri://localhost${workspace}/decision.md:12:3`,
    'decision.md:12-14',
    './decision.md:12:3-14:6',
    'decision.md#L12',
  ]) {
    expect(linkKind(conversationLinkHref(href))).toBe('file');
    expect(conversationFilePath(href, workspace)).toBe('decision.md');
  }
  expect(conversationFilePath('notes/meeting%3A12.md:8', workspace)).toBe('notes/meeting:12.md');
  expect(conversationFilePath('notes/meeting%3A12', workspace)).toBe('notes/meeting:12');
  expect(workspaceFilePath('notes/meeting:12', workspace)).toBe('notes/meeting:12');
  expect(() => conversationFilePath('../private.md:42', workspace)).toThrow();
  expect(() => conversationFilePath('javascript:42', workspace)).toThrow();
});
it('resolves conversation file links against the remote workspace', () => {
  for (const href of [
    '/home/fixture/project/decision.md',
    'tauri://localhost/home/fixture/project/decision.md',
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
});
