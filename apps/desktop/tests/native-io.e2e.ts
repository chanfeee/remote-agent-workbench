import { $, browser, expect } from '@wdio/globals';
import { mkdirSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import type { FileContext, Transfer } from '../src/bridge/files';
import type { TextFile } from '../src/bridge/types';
import { closeContentTestWindow, contentWindows } from './content-windows';
import { invokeWindow } from './invoke';
import { gitSidebarAcceptance } from './git-sidebar-acceptance';
import { loopbackSsh } from './loopback-ssh';
import { nativeSessionRecovery } from './native-session-recovery';

const server = 'Fixture SSH';

describe('Native desktop I/O with disposable loopback SSH', () => {
  let ssh: Awaited<ReturnType<typeof loopbackSsh>>;
  let windowLabel: string;
  let main: string;
  let context: FileContext;
  const run = process.env.REMOTE_CODEX_E2E_RUN!;

  before(async () => {
    await $('button=Settings').waitForDisplayed();
    main = await browser.getWindowHandle();
    ssh = await loopbackSsh(run);
    await invokeWindow(main, 'plugin:desktop-fixtures|register_ssh', { address: ssh.address });
    await invokeWindow(main, 'workspace_open', { operationId: crypto.randomUUID(), server, path: ssh.workspace });
    windowLabel = await invokeWindow<string>(main, 'new_window', {
      target: { kind: 'workspace', server, path: ssh.workspace },
    });
    await browser.switchToWindow(windowLabel);
    await $('.file-row[data-path="first.txt"]').waitForDisplayed();
    context = await invokeWindow<FileContext>(windowLabel, 'file_context_open', {
      operationId: crypto.randomUUID(),
      server,
      path: ssh.workspace,
    });
  });

  after(async () => {
    try {
      if (windowLabel && (await browser.getWindowHandles()).includes(windowLabel))
        await closeContentTestWindow(windowLabel);
      if (main) await browser.switchToWindow(main);
    } finally {
      await ssh?.cleanup();
    }
  });

  it('confirms the SSH host and unlocks the SSH key on connect and unlocks it again on reconnect', async () => {
    const name = 'Fixture SSH Prompt';
    const target = { server: name, path: ssh.workspace };
    await browser.switchToWindow(main);
    try {
      await invokeWindow(main, 'plugin:desktop-fixtures|register_ssh', {
        address: ssh.promptAddress,
        name,
      });
      const dialog = () => $('[role="dialog"]');
      const unlockKey = async () => {
        await $('h2=Unlock SSH key').waitForDisplayed();
        await dialog().$('input[type="password"]').setValue(ssh.passphrase);
        await dialog().$('button=Connect').click();
      };
      const [opened] = await Promise.all([
        invokeWindow(main, 'workspace_open', { operationId: crypto.randomUUID(), ...target }),
        (async () => {
          await $('h2=Verify SSH host').waitForDisplayed();
          await dialog().$('button=Trust and connect').click();
          await unlockKey();
        })(),
      ]);
      expect(opened).toMatchObject(target);
      const files = await invokeWindow<FileContext>(main, 'file_context_open', {
        operationId: crypto.randomUUID(),
        ...target,
      });
      const file = { context: files.id, path: 'first.txt' };
      const read = () => invokeWindow<TextFile>(main, 'file_read', file);
      expect((await read()).text).toBe('first fixture\n');
      ssh.disconnect();
      try {
        await expect(read()).rejects.toMatchObject({ code: 'SSH_FAILED' });
      } finally {
        ssh.reconnect();
      }
      const [recovered] = await Promise.all([read(), unlockKey()]);
      expect(recovered.text).toBe('first fixture\n');
      await expect($('h2=Verify SSH host')).not.toBeDisplayed();
    } finally {
      await browser.switchToWindow(windowLabel);
    }
  });

  it('reports a real SSH outage and reconnects the existing native file context without losing it', async () => {
    const file = { context: context.id, path: 'first.txt' };
    expect((await invokeWindow<TextFile>(windowLabel, 'file_read', file)).text).toBe('first fixture\n');
    const count = ssh.connections();
    ssh.disconnect();
    try {
      await expect(invokeWindow(windowLabel, 'file_read', file)).rejects.toMatchObject({ code: 'SSH_FAILED' });
      await $('.file-row[data-path="first.txt"] .tree-label').click();
      await $('.editor-pane').$('button=Retry').waitForDisplayed();
    } finally {
      ssh.reconnect();
    }
    writeFileSync(path.join(ssh.workspace, 'first.txt'), 'content after reconnect\n');
    expect((await invokeWindow<TextFile>(windowLabel, 'file_read', file)).text).toBe('content after reconnect\n');
    expect(ssh.connections()).toBeGreaterThan(count);
    await $('.editor-pane').$('button=Retry').click();
    await $('.monaco-editor').waitForDisplayed();
    await expect($('.monaco-editor .view-lines')).toHaveText(expect.stringMatching(/content\s+after\s+reconnect/));
  });

  it('browses to a nested Git repository and displays an untracked patch in the native sidebar', () =>
    gitSidebarAcceptance(windowLabel, server));

  const codex = process.env.REMOTE_CODEX_E2E_CODEX;
  if (codex) {
    it('restores a conversation after an SSH disconnect and a server default permission change', async function () {
      this.timeout(150000);
      await nativeSessionRecovery(ssh, windowLabel, server, codex);
    });
  }

  it('delivers a platform drop to the selected file-tree folder and uploads only the granted fixture', async () => {
    const source = path.join(run, 'drop-source');
    mkdirSync(source, { mode: 0o700 });
    const name = 'system-drop.txt';
    const content = 'Synthetic native drop fixture\n';
    writeFileSync(path.join(source, name), content);
    const drag = async (phase: 'enter' | 'leave' | 'drop', selector: string) => {
      const position = await browser.execute((selector) => {
        const item = document.querySelector(selector);
        if (!item) throw new Error('Missing drop target ' + selector);
        const rect = item.getBoundingClientRect();
        return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
      }, selector);
      await invokeWindow(windowLabel, 'plugin:desktop-fixtures|drop_file', { name, phase, ...position });
    };
    const target = '.file-row[data-path="incoming"][data-upload-target="incoming"]';
    await $(target).waitForDisplayed();
    await drag('enter', target);
    await expect($('.file-drop-hint')).toHaveText('Upload to incoming');
    await drag('drop', 'main > header');
    await $('.file-drop-hint').waitForExist({ reverse: true });
    expect(await invokeWindow<Transfer[]>(windowLabel, 'transfer_list')).toEqual([]);
    await drag('enter', target);
    await drag('leave', target);
    await $('.file-drop-hint').waitForExist({ reverse: true });
    await drag('enter', target);
    await drag('drop', target);
    await $('.file-drop-hint').waitForExist({ reverse: true });
    await browser.waitUntil(
      async () =>
        (await invokeWindow<Transfer[]>(windowLabel, 'transfer_list')).some(
          (t) => t.name === name && t.status === 'completed',
        ),
      { timeout: 20000, timeoutMsg: 'The native drop did not complete a transfer' },
    );
    const saved = await invokeWindow<TextFile>(windowLabel, 'file_read', {
      context: context.id,
      path: 'incoming/' + name,
    });
    expect(saved.text).toBe(content);
  });

  it('moves a dirty editor tab to a real native window and keeps the close and save guards', async () => {
    await closeContentTestWindow(windowLabel);
    await browser.switchToWindow(main);
    await contentWindows(ssh.workspace, server);
  });
});
