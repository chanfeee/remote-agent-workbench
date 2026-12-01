import { $, expect } from '@wdio/globals';
import { execFileSync } from 'node:child_process';
import { chmodSync, existsSync, mkdirSync, writeFileSync } from 'node:fs';
import path from 'node:path';

function git(root: string, ...args: string[]) {
  return execFileSync('git', ['-C', root, ...args], { encoding: 'utf8' }).trim();
}

/** Creates a disposable source repo and destination only under the E2E run directory. */
export function prepareWorktreeFixture(repository: string, destinationParent: string) {
  mkdirSync(repository, { recursive: true, mode: 0o700 });
  execFileSync('git', ['-C', repository, 'init', '--quiet', '--initial-branch=main']);
  execFileSync('git', ['-C', repository, 'config', 'user.name', 'RAW Worktree Fixture']);
  execFileSync('git', ['-C', repository, 'config', 'user.email', 'raw-worktree-fixture@example.invalid']);
  writeFileSync(path.join(repository, 'tracked.txt'), 'synthetic worktree fixture\n');
  execFileSync('git', ['-C', repository, 'add', '--all']);
  execFileSync('git', ['-C', repository, 'commit', '--quiet', '-m', 'synthetic fixture']);
  mkdirSync(destinationParent, { recursive: true, mode: 0o700 });
  mkdirSync(path.join(destinationParent, 'already-there'), { mode: 0o700 });

  if (process.platform !== 'win32') {
    const hook = path.join(repository, '.git', 'hooks', 'post-checkout');
    writeFileSync(hook, '#!/bin/sh\nprintf invoked > "$PWD/.raw-worktree-hook-ran"\n');
    chmodSync(hook, 0o700);
  }
}

/** Drives the product slash command through the remote directory lease and Tauri worktree command. */
export async function worktreeAcceptance(
  server: string,
  sessionId: string,
  repository: string,
  destinationParent: string,
) {
  const selectedSessionId = await $('footer[aria-label="Workspace status"]').getAttribute('data-session-id');
  expect(selectedSessionId).toBe(sessionId);
  const branchBefore = git(repository, 'branch', '--show-current');
  const headBefore = git(repository, 'rev-parse', 'HEAD');
  const statusBefore = git(repository, 'status', '--porcelain=v1');

  const input = $('textarea[aria-label="Message Codex"]');
  await input.setValue('/worktree');
  await $('.slash-menu').$('button*=/worktree').click();
  const dialog = $('[role="dialog"]');
  await dialog.waitForDisplayed();
  await expect(dialog).toHaveText(expect.stringContaining(`Create worktree · ${server}`));

  await dialog.$('input[placeholder="/workspace/project"]').setValue(destinationParent);
  await dialog.$('button=Browse').click();
  await dialog.$('.directory-picker').waitForDisplayed();
  await dialog.$('.directory-picker').$('button=already-there').waitForDisplayed();

  const name = dialog.$('input[placeholder="feature-name"]');
  const create = dialog.$('button=Create worktree');
  await name.setValue('already-there');
  await create.click();
  await expect(dialog.$('[role="alert"]')).toHaveText(
    expect.stringContaining('Choose a new, empty destination name; existing files are never overwritten.'),
  );
  await expect(dialog).toBeDisplayed();

  await name.setValue('bad/nested');
  await expect(create).toBeDisabled();
  await name.setValue('review-copy');
  await create.click();
  await dialog.waitForExist({ reverse: true });

  const destination = path.join(destinationParent, 'review-copy');
  await expect($('section.chat[aria-label="New conversation"]')).toBeDisplayed();
  await expect($('.chat[aria-label="New conversation"] .messages')).toHaveText(
    expect.stringContaining(`${server} · ${destination}`),
  );
  await expect($('textarea[aria-label="Message Codex"]')).toBeDisplayed();
  await expect($('footer[data-session-id]')).not.toExist();

  expect(git(repository, 'branch', '--show-current')).toBe(branchBefore);
  expect(git(repository, 'rev-parse', 'HEAD')).toBe(headBefore);
  expect(git(repository, 'status', '--porcelain=v1')).toBe(statusBefore);
  expect(git(destination, 'rev-parse', 'HEAD')).toBe(headBefore);
  expect(git(destination, 'rev-parse', '--abbrev-ref', 'HEAD')).toBe('HEAD');
  if (process.platform !== 'win32') expect(existsSync(path.join(destination, '.raw-worktree-hook-ran'))).toBe(false);
}
