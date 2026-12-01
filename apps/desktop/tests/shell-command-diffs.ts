import { $, browser, expect } from '@wdio/globals';
import type { GitStatusReport } from '../src/bridge/files';
import type { HistoryPage } from '../src/bridge/types';
import { artifactPath } from './e2e-artifacts';
import { newSession } from './navigation-controls';

type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;

export async function shellCommandDiffs(invoke: Invoke, workspace: string): Promise<string> {
  const git = await invoke<GitStatusReport>('file_git_status', { context: workspace });
  expect(git.available).toBe(false);

  await $('button[aria-label="Session mode"]').click();
  await $('.mode-menu').$('button*=Code').click();
  const prompt = 'Create one file with shell redirection and another with a Python-computed filename.';
  await $('textarea[aria-label="Message Codex"]').setValue(prompt);
  await $('button[aria-label="Send message"]').click();
  await expect($('.messages')).toHaveText(expect.stringContaining('Created the shell and Python files.'));
  await $('.working').waitForExist({ reverse: true });
  const footer = $('footer[data-session-id]');
  await footer.waitForDisplayed();
  const session = await footer.getAttribute('data-session-id');
  if (!session) throw new Error('The first message did not create a persistent session ID.');

  const diffLinks = () => $$('.tool-changes button.diff-link');
  const linkFor = async (path: string) => {
    const links = await diffLinks();
    for (const link of links) if ((await link.getText()).includes(path)) return link;
    throw new Error(`No file diff entry contains ${path}.`);
  };
  const shellFile = await linkFor('shell-redirection.txt');
  const pythonFile = await linkFor('computed-42.txt');
  await expect(shellFile).toBeDisplayed();
  await expect(pythonFile).toBeDisplayed();
  const command = $('.tool[data-kind="commandExecution"]');
  await expect(command.$$('.diff-link')).toBeElementsArrayOfSize(2);
  await expect(command.$('.tool-heading')).toHaveAttribute('aria-expanded', 'false');
  await expect(command.$('.tool-changes')).toBeDisplayed();
  const changes = command.$('.tool-changes');
  await expect(changes.$('small')).toHaveText('Workspace changes during command');

  const openDiff = async (path: string, expected: string) => {
    await (await linkFor(path)).click();
    const editor = $('.editor-pane');
    await expect(editor.$('.change-source')).toHaveText('Workspace changes during command');
    const diff = editor.$('[aria-label="File changes"]');
    await expect(diff).toHaveText(expect.stringContaining(expected));
    return diff;
  };
  const shellDiff = await openDiff('shell-redirection.txt', '+new line');
  await expect(shellDiff).toHaveText(expect.stringContaining('−old line'));
  await expect(shellDiff).not.toHaveText(expect.stringContaining('computed content'));
  await browser.saveScreenshot(artifactPath('shell-diff-existing-file.png'));
  const pythonDiff = await openDiff('computed-42.txt', '+computed content');
  await expect(pythonDiff).not.toHaveText(expect.stringContaining('old line'));
  await expect(pythonDiff).not.toHaveText(expect.stringContaining('new line'));
  await browser.saveScreenshot(artifactPath('shell-diff-python-file.png'));

  const history = await invoke<HistoryPage>('session_history', { id: session, cursor: null });
  const changedCommand = history.turns
    .flatMap((turn) => turn.items)
    .map((item) => item.tool)
    .find(
      (tool) =>
        tool?.kind === 'commandExecution' &&
        tool.changes.some((change) => change.path.includes('shell-redirection.txt')),
    );
  const paths = changedCommand?.changes.map((change) => change.path) ?? [];
  expect(paths).toHaveLength(2);
  expect(paths).toEqual(
    expect.arrayContaining([
      expect.stringContaining('shell-redirection.txt'),
      expect.stringContaining('computed-42.txt'),
    ]),
  );
  expect(changedCommand?.changes.find((change) => change.path.includes('shell-redirection.txt'))?.diff).toContain(
    '-old line',
  );
  expect(changedCommand?.changes.find((change) => change.path.includes('shell-redirection.txt'))?.diff).toContain(
    '+new line',
  );
  expect(changedCommand?.changes.find((change) => change.path.includes('computed-42.txt'))?.diff).toContain(
    '+computed content',
  );

  await newSession();
  await expect($$('.tool-changes')).toBeElementsArrayOfSize(0);
  await $(`[data-session-id="${session}"] .tree-label`).click();
  await expect($('.messages')).toHaveText(expect.stringContaining('Created the shell and Python files.'));
  await expect(await linkFor('shell-redirection.txt')).toBeDisplayed();
  await expect(await linkFor('computed-42.txt')).toBeDisplayed();
  const previousDiff = $('.editor-pane [aria-label="File changes"]');
  await expect(previousDiff).toHaveText(expect.stringContaining('+computed content'));
  await expect(previousDiff).not.toHaveText(expect.stringContaining('−old line'));
  const restored = await openDiff('shell-redirection.txt', '+new line');
  await expect(restored).toHaveText(expect.stringContaining('−old line'));
  await expect(restored).not.toHaveText(expect.stringContaining('computed content'));
  await browser.saveScreenshot(artifactPath('shell-diff-history-reopen.png'));
  return session;
}
