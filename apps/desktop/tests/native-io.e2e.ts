import { $, browser, expect } from '@wdio/globals';
import { mkdirSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import type { FileContext, Transfer } from '../src/bridge/files';
import type { ConfigReport, HistoryPage, SessionOpened, SessionSnapshot, TextFile } from '../src/bridge/types';
import { closeContentTestWindow, contentWindows } from './content-windows';
import { artifactPath } from './e2e-artifacts';
import { invokeWindow } from './invoke';
import { loopbackSsh } from './loopback-ssh';
import { nativeIoText, startNativeIoModel } from './native-io-model';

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

  const codex = process.env.REMOTE_CODEX_E2E_CODEX;
  if (codex) {
    it('restores a conversation after an SSH disconnect and a server default permission change', async function () {
      this.timeout(90000);
      const model = await startNativeIoModel();
      let id: string | undefined;
      try {
        const home = process.env.CODEX_HOME!;
        mkdirSync(home, { recursive: true, mode: 0o700 });
        writeFileSync(
          path.join(home, 'config.toml'),
          [
            'model="fixture-model"',
            'model_provider="fixture"',
            '[model_providers.fixture]',
            'name="Fixture only"',
            `base_url="http://127.0.0.1:${model.port}/v1"`,
            'wire_api="responses"',
            'requires_openai_auth=false',
            '[analytics]',
            'enabled=false',
          ].join('\n'),
          { mode: 0o600 },
        );
        await invokeWindow(windowLabel, 'native_select', { path: codex });
        await $('.new-session-row').click();
        const input = $('textarea[aria-label="Message Codex"]');
        await input.setValue('Start the synthetic SSH conversation.');
        await $('button[aria-label="Send message"]').click();
        await expect($('.messages')).toHaveText(expect.stringContaining(nativeIoText.initial), { wait: 35000 });
        const footer = $('footer[data-session-id]');
        id = (await footer.getAttribute('data-session-id')) ?? undefined;
        if (!id) throw new Error('Fixture conversation ID was not visible');
        const snapshot = () => invokeWindow<SessionSnapshot>(windowLabel, 'session_snapshot', { id });
        const history = (sessionId: string) =>
          invokeWindow<HistoryPage>(windowLabel, 'session_history', { id: sessionId });
        await browser.waitUntil(async () => (await snapshot()).turn === null);
        expect(model.requestCount()).toBe(1);
        const status = $(`footer[data-session-id="${id}"] [role="status"]`);
        await expect(status).toHaveText('Ready');

        await input.setValue('Keep this turn active while SSH reconnects.');
        await $('button[aria-label="Send message"]').click();
        await browser.waitUntil(async () => model.activeRequestReceived() && (await snapshot()).turn !== null, {
          timeout: 15000,
          timeoutMsg: 'The synthetic model request did not remain an active conversation turn.',
        });
        const activeTurnId = (await snapshot()).turn;
        if (!activeTurnId) throw new Error('Fixture turn was not active before the SSH outage');
        const count = ssh.connections();
        ssh.disconnect();
        try {
          await expect(status).toHaveText(expect.stringContaining('Reconnecting to remote execution environment'), {
            wait: 15000,
          });
          model.sendActiveDelta();
          await expect($('.messages')).toHaveText(expect.stringContaining(nativeIoText.partial), { wait: 10000 });
          await expect(status).toHaveText(expect.stringContaining('Reconnecting to remote execution environment'));
          await browser.saveScreenshot(artifactPath('active-turn-ssh-reconnecting.png'));
        } finally {
          ssh.reconnect();
        }
        await expect(status).toHaveText('Ready', { wait: 25000 });
        expect(await snapshot()).toMatchObject({
          closed: false,
          turn: activeTurnId,
          environment: { status: 'ready' },
        });
        expect(ssh.connections()).toBeGreaterThan(count);
        model.finishActiveResponse();
        const activeReply = nativeIoText.active;
        await expect($('.messages')).toHaveText(expect.stringContaining(activeReply), { wait: 35000 });
        await browser.waitUntil(async () => (await snapshot()).turn === null);
        expect(model.requestCount()).toBe(2);
        const retained = await history(id);
        expect(retained.session.id).toBe(id);
        const retainedText = retained.turns.flatMap((turn) => turn.items.map((item) => item.text));
        expect(retainedText).toContain(nativeIoText.initial);
        expect(retainedText).toContain(activeReply);

        await input.setValue('Unsent draft across the fixture outage');
        const idleCount = ssh.connections();
        ssh.disconnect();
        try {
          await expect(status).toHaveText(expect.stringContaining('Reconnecting to remote execution environment'), {
            wait: 15000,
          });
        } finally {
          ssh.reconnect();
        }
        await expect(status).toHaveText('Ready', { wait: 25000 });
        expect(await snapshot()).toMatchObject({ closed: false, turn: null, environment: { status: 'ready' } });
        expect(ssh.connections()).toBeGreaterThan(idleCount);
        await expect(input).toHaveValue('Unsent draft across the fixture outage');
        await expect($('.messages')).toHaveText(expect.stringContaining(nativeIoText.initial));
        await expect($('.messages')).toHaveText(expect.stringContaining(activeReply));
        expect(model.requestCount()).toBe(2);

        const setMode = async (mode: 'sandboxed' | 'unrestricted') => {
          const report = await invokeWindow<ConfigReport>(windowLabel, 'server_config', { name: server });
          await invokeWindow(windowLabel, 'server_config', {
            name: server,
            updates: [['execution.mode', mode]],
            revision: report.saved_revision,
          });
        };
        const open = (resume: string | null) =>
          invokeWindow<SessionOpened>(windowLabel, 'session_open', {
            operationId: crypto.randomUUID(),
            input: { server, path: ssh.workspace, resume, takeover: false },
          });
        await invokeWindow(windowLabel, 'session_close', { id });
        await setMode('unrestricted');
        try {
          const reopened = await open(id);
          expect(reopened).toMatchObject({
            status: 'open',
            has_history: true,
            session: { id },
            settings: { full_access: false },
          });
          const reopenedHistory = await history(id);
          expect(reopenedHistory.session.id).toBe(id);
          const reopenedText = reopenedHistory.turns.flatMap((turn) => turn.items.map((item) => item.text));
          expect(reopenedText).toContain(nativeIoText.initial);
          expect(reopenedText).toContain(activeReply);
          expect(model.requestCount()).toBe(2);

          const fresh = await open(null);
          if (fresh.status !== 'open') throw new Error('Unexpected trust prompt in fixture workspace');
          try {
            expect(fresh.settings.full_access).toBe(true);
            expect(fresh.session.id).not.toBe(id);
          } finally {
            await invokeWindow(windowLabel, 'session_close', { id: fresh.session.id });
          }
          await invokeWindow(windowLabel, 'session_action', {
            id,
            action: { action: 'submit', text: 'Continue the existing fixture conversation.' },
          });
          await browser.waitUntil(async () => model.requestCount() === 3 && (await snapshot()).turn === null);
          expect((await history(id)).turns).toHaveLength(3);
        } finally {
          await setMode('sandboxed');
        }
      } finally {
        try {
          model.sendActiveDelta();
          model.finishActiveResponse();
          if (id) await invokeWindow(windowLabel, 'session_close', { id });
        } finally {
          await model.close();
        }
      }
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
