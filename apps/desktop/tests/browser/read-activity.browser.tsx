import { beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import { defaultAppPreferences } from '../../src/bridge/preferences';
import { ToolMessage } from '../../src/chat/ToolMessage';
import { acceptPreferences } from '../../src/settings/preferences';
import { render } from './render';

vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: vi.fn(),
}));
const invoke = vi.mocked(call);
let revision = 0;
beforeEach(() => {
  invoke.mockReset();
  acceptPreferences({ ...defaultAppPreferences, language: 'en', revision: ++revision });
});

const command = "/bin/zsh -lc 'cat fixture.txt'";
const file = { name: 'fixture.txt', path: '/workspace/fixture.txt' };
const tool = {
  id: 'command',
  kind: 'commandExecution',
  title: command,
  input: `${command}\n\nDirectory: /workspace\nExit code: 1`,
  output: 'cat: fixture.txt: No such file or directory\n',
  status: 'failed',
  changes: [],
};

it('localizes a native read heading and preserves its failure details', async () => {
  const read = { ...tool, read_files: [file] };
  render(<ToolMessage tool={read} report={vi.fn()} onDiff={vi.fn()} />);
  const heading = page.getByRole('button', { name: 'Read fixture.txt Failed' });
  await expect.element(heading).toHaveAttribute('aria-expanded', 'false');
  await heading.click();
  await expect.element(page.getByText(command, { exact: false })).toBeVisible();
  await expect.element(page.getByText('Directory: /workspace', { exact: false })).toBeVisible();
  await expect.element(page.getByText('Exit code: 1', { exact: false })).toBeVisible();
  await expect.element(page.getByText(tool.output.trim(), { exact: true })).toBeVisible();
  await expect.element(page.getByText(file.path, { exact: true })).toBeVisible();

  acceptPreferences({ ...defaultAppPreferences, language: 'zh-CN', revision: ++revision });
  await expect
    .element(page.getByRole('button', { name: '读取 fixture.txt 失败' }))
    .toHaveAttribute('aria-expanded', 'true');
});

it('summarizes restored reads, preserves their distinct paths, and loads output on expansion', async () => {
  const second = { name: 'fixture.txt', path: '/workspace/folder/fixture.txt' };
  const source = { session: 'session', turn: 'turn', item: tool.id, cursor: null };
  const read = {
    ...tool,
    input: tool.input.replace('Exit code: 1', 'Exit code: 0'),
    output: '',
    output_source: source,
    status: 'completed',
    read_files: [file, second],
  };
  invoke.mockResolvedValueOnce({ text: 'First file and second file', next_offset: null });
  render(<ToolMessage tool={read} report={vi.fn()} onDiff={vi.fn()} />);
  const heading = page.getByRole('button', { name: 'Read 2 files Done' });
  await expect.element(heading).toHaveAttribute('aria-expanded', 'false');
  expect(invoke).not.toHaveBeenCalled();
  await heading.click();
  await expect.element(page.getByText(command, { exact: false })).toBeVisible();
  await expect.element(page.getByText(file.path, { exact: true })).toBeVisible();
  await expect.element(page.getByText(second.path, { exact: true })).toBeVisible();
  await expect.element(page.getByText('First file and second file', { exact: true })).toBeVisible();
  expect(invoke).toHaveBeenCalledExactlyOnceWith('session_tool_output', { id: source.session, source, offset: 0 });

  acceptPreferences({ ...defaultAppPreferences, language: 'zh-CN', revision: ++revision });
  await expect.element(page.getByRole('button', { name: '读取 2 个文件 已完成' })).toBeVisible();
});

it('keeps legacy commands and commands with observed workspace changes as shell activity', async () => {
  const change = { path: 'fixture.txt', diff: '@@ -1 +1 @@\n-before\n+after\n' };
  const changed = { ...tool, id: 'changed', changes: [change], read_files: [file] };
  const select = vi.fn();
  render(
    <>
      <ToolMessage tool={tool} report={vi.fn()} onDiff={vi.fn()} />
      <ToolMessage tool={changed} report={vi.fn()} onDiff={select} />
    </>,
  );
  await expect.element(page.getByRole('button', { name: `${command} Failed` }).first()).toBeVisible();
  await expect.element(page.getByRole('button', { name: `${command} Failed` }).nth(1)).toBeVisible();
  await page.getByRole('button', { name: change.path }).click();
  expect(select).toHaveBeenCalledExactlyOnceWith({ ...change, source: 'command' });
});
