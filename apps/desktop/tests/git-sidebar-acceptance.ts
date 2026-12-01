import { $, browser, expect } from '@wdio/globals';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import type { CurrentWorkspace } from '../src/bridge/files';
import { closeContentTestWindow } from './content-windows';
import { artifactPath } from './e2e-artifacts';
import { invokeWindow } from './invoke';

export async function gitSidebarAcceptance(windowLabel: string, server: string) {
  const parent = mkdtempSync('/private/tmp/raw-native-git-');
  const repo = path.join(parent, 'nested');
  const location = { server, path: parent };
  let gitWindow: string | undefined;
  let registered = false;
  try {
    mkdirSync(repo);
    const git = (...args: string[]) => execFileSync('git', ['-C', repo, ...args], { encoding: 'utf8' });
    const write = (file: string, line: string) => writeFileSync(path.join(repo, file), `${line}\n`);
    git('init', '-q', '--initial-branch=topic');
    write('both.txt', 'baseline');
    write('unstaged.txt', 'original');
    git('add', 'both.txt', 'unstaged.txt');
    git(
      '-c',
      'user.name=Git Fixture',
      '-c',
      'user.email=fixture@example.invalid',
      '-c',
      'commit.gpgSign=false',
      'commit',
      '-qm',
      'fixture baseline',
    );
    write('both.txt', 'index');
    git('add', 'both.txt');
    write('both.txt', 'working');
    write('unstaged.txt', 'modified');
    write('untracked.txt', 'new contents');
    const initialStatus = git('status', '--porcelain=v1');
    const workspace = await invokeWindow<CurrentWorkspace>(windowLabel, 'workspace_open', {
      ...location,
      operationId: crypto.randomUUID(),
    });
    registered = true;
    try {
      gitWindow = await invokeWindow<string>(windowLabel, 'new_window', {
        target: { kind: 'workspace', ...location },
      });
    } finally {
      await invokeWindow(windowLabel, 'workspace_close', { id: workspace.id });
    }
    await browser.switchToWindow(gitWindow);
    await $('.file-row[data-path="nested"]').waitForDisplayed();
    await $('section[aria-label="Start working"] button[aria-label="New session"]').click();
    const input = $('textarea[aria-label="Message Codex"]');
    await input.setValue('Keep this draft in the parent workspace.');

    await $('button[aria-label="Workspace Git Changes"]').click();
    const panel = $('[aria-label="Workspace Git Changes"].git-sidebar');
    await expect(panel).toHaveText(expect.stringContaining('Git is unavailable for this directory.'));
    await panel.$('button[aria-label="Choose Git repository"]').click();
    const picker = $('[role="dialog"]');
    const directory = picker.$('input[placeholder="/workspace/project"]');
    await expect(directory).toHaveValue(parent);
    await picker.$('button=Browse').click();
    await picker.$('button=nested').click();
    await expect(directory).toHaveValue(repo);
    const useRepository = picker.$('button=Use this repository');
    await useRepository.waitForEnabled();
    await useRepository.click();
    await picker.waitForExist({ reverse: true });
    await expect(panel.$('.git-location small')).toHaveText(`${server} · ${repo}`);
    await expect(panel).toHaveText(expect.stringContaining('topic'));
    const staged = panel.$('[aria-label="Staged"]');
    const working = panel.$('[aria-label="Working tree"]');
    const untracked = panel.$('[aria-label="Untracked"]');
    const diff = $('[aria-label="File changes"]');
    await expect(working.$('button[title="unstaged.txt"]')).toBeDisplayed();
    await expect(working.$('button[title="untracked.txt"]')).not.toExist();
    await expect(staged.$('button[title="untracked.txt"]')).not.toExist();
    await staged.$('button[title="both.txt"]').click();
    await expect(diff).toHaveText(expect.stringContaining('+index'));
    await working.$('button[title="both.txt"]').click();
    await expect(diff).toHaveText(expect.stringContaining('+working'));
    await untracked.$('button[title="untracked.txt"]').click();
    await expect(diff).toHaveText(expect.stringContaining('+new contents'));
    await expect(diff.$('.change-source')).toHaveText('Git Changes');
    await expect(input).toHaveValue('Keep this draft in the parent workspace.');
    await browser.saveScreenshot(artifactPath('git-sidebar-nested-untracked.png'));
    await $('[aria-label="Git diff"]').$('button=Open file').click();
    await expect($('.editor-file-path')).toHaveText(path.join(repo, 'untracked.txt'));
    await panel.$('button[aria-label="Close Git changes"]').click();
    await $('.monaco-editor').waitForExist();
    // WebDriver can address this WebView while its native window is in the background.
    await invokeWindow(gitWindow, 'plugin:window|set_focus', { label: gitWindow });
    await browser.waitUntil(() => browser.execute(() => !document.hidden));
    await expect($('.monaco-editor .view-lines')).toHaveText(expect.stringMatching(/new\s+contents/));
    await expect(diff).not.toExist();
    await expect(input).toHaveValue('Keep this draft in the parent workspace.');
    expect(git('status', '--porcelain=v1')).toBe(initialStatus);
    await input.setValue('');
  } finally {
    if (gitWindow && (await browser.getWindowHandles()).includes(gitWindow)) {
      await browser.switchToWindow(gitWindow);
      const input = $('textarea[aria-label="Message Codex"]');
      if (await input.isExisting()) await input.setValue('');
      await closeContentTestWindow(gitWindow);
    }
    await browser.switchToWindow(windowLabel);
    if (registered) await invokeWindow(windowLabel, 'workspace_remove', location);
    rmSync(parent, { recursive: true, force: true });
  }
}
