import { $, browser, expect } from '@wdio/globals';
import { mkdirSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import path from 'node:path';
import type { FileContext, Transfer } from '../src/bridge/files';
import type { ConfigReport, HistoryPage, SessionOpened, SessionSnapshot, TextFile } from '../src/bridge/types';
import { closeContentTestWindow, contentWindows } from './content-windows';
import { invokeWindow } from './invoke';
import { loopbackSsh } from './loopback-ssh';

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
      let requests = 0;
      const reply = 'Fixture conversation is ready.';
      const model = createServer((request, response) => {
        if (request.method !== 'POST' || request.url !== '/v1/responses') {
          response.writeHead(404).end();
          return;
        }
        request.on('end', () => {
          requests++;
          const item = {
            id: `fixture_message_${requests}`,
            type: 'message',
            role: 'assistant',
            status: 'completed',
            content: [{ type: 'output_text', text: reply, annotations: [] }],
          };
          const completed = {
            id: `response_${requests}`,
            object: 'response',
            status: 'completed',
            output: [item],
            usage: { input_tokens: 1, output_tokens: 1, total_tokens: 2, input_tokens_details: { cached_tokens: 0 } },
          };
          const events = [
            { type: 'response.created', response: { ...completed, status: 'in_progress', output: [] } },
            { type: 'response.output_item.added', output_index: 0, item: { ...item, status: 'in_progress' } },
            { type: 'response.output_item.done', output_index: 0, item },
            { type: 'response.completed', response: completed },
          ];
          response.writeHead(200, { 'Content-Type': 'text/event-stream' });
          response.end(events.map((event) => `data: ${JSON.stringify(event)}\n\n`).join(''));
        });
        request.resume();
      });
      await new Promise<void>((resolve, reject) => {
        model.once('error', reject);
        model.listen(0, '127.0.0.1', resolve);
      });
      let id: string | undefined;
      try {
        const address = model.address();
        if (!address || typeof address === 'string') throw new Error('Loopback model port unavailable');
        const home = process.env.CODEX_HOME!;
        mkdirSync(home, { recursive: true, mode: 0o700 });
        writeFileSync(
          path.join(home, 'config.toml'),
          [
            'model="fixture-model"',
            'model_provider="fixture"',
            '[model_providers.fixture]',
            'name="Fixture only"',
            `base_url="http://127.0.0.1:${address.port}/v1"`,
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
        await expect($('.messages')).toHaveText(expect.stringContaining(reply), { wait: 35000 });
        const footer = $('footer[data-session-id]');
        id = (await footer.getAttribute('data-session-id')) ?? undefined;
        if (!id) throw new Error('Fixture conversation ID was not visible');
        const snapshot = () => invokeWindow<SessionSnapshot>(windowLabel, 'session_snapshot', { id });
        await browser.waitUntil(async () => (await snapshot()).turn === null);
        expect(requests).toBe(1);
        await input.setValue('Unsent draft across the fixture outage');
        const status = $(`footer[data-session-id="${id}"] [role="status"]`);
        await expect(status).toHaveText('Ready');
        const count = ssh.connections();
        ssh.disconnect();
        try {
          await expect(status).toHaveText(expect.stringContaining('Reconnecting'), { wait: 15000 });
        } finally {
          ssh.reconnect();
        }
        await expect(status).toHaveText('Ready', { wait: 25000 });
        expect(await snapshot()).toMatchObject({ closed: false, turn: null, environment: { status: 'ready' } });
        expect(ssh.connections()).toBeGreaterThan(count);
        await expect(input).toHaveValue('Unsent draft across the fixture outage');
        await expect($('.messages')).toHaveText(expect.stringContaining(reply));
        expect(requests).toBe(1);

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
        const history = (sessionId: string) =>
          invokeWindow<HistoryPage>(windowLabel, 'session_history', { id: sessionId });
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
          expect((await history(id)).turns[0]?.items).toContainEqual(expect.objectContaining({ text: reply }));
          expect(requests).toBe(1);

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
          await browser.waitUntil(async () => requests === 2 && (await snapshot()).turn === null);
          expect((await history(id)).turns).toHaveLength(2);
        } finally {
          await setMode('sandboxed');
        }
      } finally {
        try {
          if (id) await invokeWindow(windowLabel, 'session_close', { id });
        } finally {
          model.closeAllConnections();
          await new Promise<void>((resolve) => model.close(() => resolve()));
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
