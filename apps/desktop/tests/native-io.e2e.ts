import { $, browser, expect } from '@wdio/globals';
import { mkdirSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import type { FileContext, Transfer } from '../src/bridge/files';
import type {
  ConfigReport,
  HistoryPage,
  SessionOpened,
  SessionSnapshot,
  TextFile,
  ToolItem,
} from '../src/bridge/types';
import { closeContentTestWindow, contentWindows } from './content-windows';
import { artifactPath } from './e2e-artifacts';
import { invokeWindow } from './invoke';
import { gitSidebarAcceptance } from './git-sidebar-acceptance';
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

  it('browses to a nested Git repository and displays an untracked patch in the native sidebar', () =>
    gitSidebarAcceptance(windowLabel, server));

  const codex = process.env.REMOTE_CODEX_E2E_CODEX;
  if (codex) {
    it('restores a conversation after an SSH disconnect and a server default permission change', async function () {
      this.timeout(150000);
      const model = await startNativeIoModel(ssh.workspace);
      let id: string | undefined;
      let otherId: string | undefined;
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
        const sessionId = await footer.getAttribute('data-session-id');
        if (!sessionId) throw new Error('Fixture conversation ID was not visible');
        id = sessionId;
        const snapshot = () => invokeWindow<SessionSnapshot>(windowLabel, 'session_snapshot', { id });
        const expectSettings = async (
          expected: Pick<SessionSnapshot['settings'], 'full_access' | 'approval_policy' | 'reviewer'>,
        ) => {
          await browser.waitUntil(
            async () => {
              const settings = (await snapshot()).settings;
              return (
                settings.full_access === expected.full_access &&
                settings.approval_policy === expected.approval_policy &&
                settings.reviewer === expected.reviewer
              );
            },
            { timeout: 10000, timeoutMsg: `Session settings did not become ${JSON.stringify(expected)}` },
          );
          expect((await snapshot()).settings).toMatchObject(expected);
        };
        const chooseReviewer = async (label: 'Ask for approval' | 'Auto-review') => {
          await $('button[aria-label="Permissions"]').click();
          await $('.permissions-menu').waitForDisplayed();
          await $('.permissions-menu').$(`button*=${label}`).click();
          await $('.permissions-menu').waitForExist({ reverse: true });
        };
        const chooseFullAccess = async () => {
          await $('button[aria-label="Permissions"]').click();
          await $('.permissions-menu').waitForDisplayed();
          await $('.permissions-menu').$('button*=Full Access').click();
          const confirmation = $('[role="dialog"]');
          await expect(confirmation).toHaveText(expect.stringContaining('Enable Full Access?'));
          await confirmation.$('button=Enable Full Access').click();
          await confirmation.waitForExist({ reverse: true });
          await $('button[aria-label="Permissions"]').waitForEnabled();
        };
        const history = (sessionId: string) =>
          invokeWindow<HistoryPage>(windowLabel, 'session_history', { id: sessionId });
        const openFresh = () =>
          invokeWindow<SessionOpened>(windowLabel, 'session_open', {
            operationId: crypto.randomUUID(),
            input: { server, path: ssh.workspace, resume: null, takeover: false, mcp_source: null },
          });
        const sessionFooter = () => $(`footer[data-session-id="${id}"]`);
        const status = () => sessionFooter().$('[role="status"]');
        const sessionRow = `.session-row[data-session-id="${id}"]`;
        const sessionLabel = () => $(`${sessionRow} .tree-label`);
        const closeSelectedSession = async () => {
          await expect(sessionLabel()).toHaveAttribute('aria-selected', 'true');
          await browser.execute((selector) => {
            document
              .querySelector(selector)!
              .dispatchEvent(
                new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 100, clientY: 220 }),
              );
          }, sessionRow);
          await $('[role="menuitem"]=Close session').click();
          await $('button=Resume session').waitForDisplayed();
        };
        const resumeSelectedSession = async (label: 'Auto-review' | 'Full Access') => {
          await $('button=Resume session').click();
          await expect(sessionLabel()).toHaveAttribute('aria-selected', 'true');
          await expect($('footer[data-session-id]')).toHaveAttribute('data-session-id', sessionId);
          await expect(status()).toHaveText('Ready', { wait: 25000 });
          const permissions = $('.chat button[aria-label="Permissions"]');
          await expect(permissions).toBeEnabled();
          await expect(permissions).toHaveText(label);
          expect(await snapshot()).toMatchObject({ closed: false, turn: null, environment: { status: 'ready' } });
        };
        const disconnectSession = async (turn: string | null) => {
          await sessionFooter().$('button[aria-label="Disconnect session"]').click();
          if (turn) {
            const confirmation = $('[role="dialog"]');
            await expect(confirmation).toHaveText(expect.stringContaining('Disconnect this session?'));
            await confirmation.$('button=Disconnect session').click();
          }
          await browser.waitUntil(
            async () => {
              const state = await snapshot();
              return !state.closed && state.turn === turn && state.environment.status === 'disconnected';
            },
            {
              timeout: 15000,
              timeoutMsg: 'The selected session did not enter its manually disconnected state.',
            },
          );
          await expect(status()).toHaveText('Manually disconnected');
          await sessionFooter().$('button[aria-label="Reconnect session"]').waitForDisplayed();
        };
        const holdManualDisconnect = async (turn: string | null, otherSession?: string) => {
          const started = Date.now();
          let remainedDisconnected = true;
          let otherRemainedReady = true;
          let remainedWithoutToolResult = true;
          await browser.waitUntil(
            async () => {
              const state = await snapshot();
              remainedDisconnected &&=
                !state.closed && state.turn === turn && state.environment.status === 'disconnected';
              remainedWithoutToolResult &&= model.manualToolOutputOccurrences() === 0;
              if (otherSession) {
                const other = await invokeWindow<SessionSnapshot>(windowLabel, 'session_snapshot', {
                  id: otherSession,
                });
                otherRemainedReady &&= !other.closed && other.turn === null && other.environment.status === 'ready';
              }
              return Date.now() - started >= 6000;
            },
            {
              timeout: 8000,
              interval: 500,
              timeoutMsg: 'The manual disconnect did not remain observable through the automatic retry interval.',
            },
          );
          expect(remainedDisconnected).toBe(true);
          expect(remainedWithoutToolResult).toBe(true);
          expect(otherRemainedReady).toBe(true);
          await expect(status()).toHaveText('Manually disconnected');
        };
        const reconnectSession = async (turn: string | null, allowTurnFinish = false) => {
          await sessionFooter().$('button[aria-label="Reconnect session"]').click();
          await browser.waitUntil(
            async () => {
              const state = await snapshot();
              const turnMatches = state.turn === turn || (allowTurnFinish && state.turn === null);
              return !state.closed && turnMatches && state.environment.status === 'ready';
            },
            {
              timeout: 25000,
              timeoutMsg: 'Reconnect did not restore the selected session.',
            },
          );
          await expect(status()).toHaveText('Ready');
          await sessionFooter().$('button[aria-label="Disconnect session"]').waitForDisplayed();
        };
        await browser.waitUntil(async () => (await snapshot()).turn === null);
        expect(model.requestCount()).toBe(1);
        await expect(status()).toHaveText('Ready');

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
          await expect(status()).toHaveText(expect.stringContaining('Reconnecting to remote execution environment'), {
            wait: 15000,
          });
          model.sendActiveDelta();
          await expect($('.messages')).toHaveText(expect.stringContaining(nativeIoText.partial), { wait: 10000 });
          await expect(status()).toHaveText(expect.stringContaining('Reconnecting to remote execution environment'));
          await browser.saveScreenshot(artifactPath('active-turn-ssh-reconnecting.png'));
        } finally {
          ssh.reconnect();
        }
        await expect(status()).toHaveText('Ready', { wait: 25000 });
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
          await expect(status()).toHaveText(expect.stringContaining('Reconnecting to remote execution environment'), {
            wait: 15000,
          });
        } finally {
          ssh.reconnect();
        }
        await expect(status()).toHaveText('Ready', { wait: 25000 });
        expect(await snapshot()).toMatchObject({ closed: false, turn: null, environment: { status: 'ready' } });
        expect(ssh.connections()).toBeGreaterThan(idleCount);
        await expect(input).toHaveValue('Unsent draft across the fixture outage');
        await expect($('.messages')).toHaveText(expect.stringContaining(nativeIoText.initial));
        await expect($('.messages')).toHaveText(expect.stringContaining(activeReply));
        expect(model.requestCount()).toBe(2);

        // Change the reviewer away from and back to the user choice before the
        // explicit pause, so reconnect checks an observed session preference.
        await chooseReviewer('Auto-review');
        await expectSettings({ full_access: false, approval_policy: 'on-request', reviewer: 'auto_review' });
        await chooseReviewer('Ask for approval');
        await expectSettings({ full_access: false, approval_policy: 'on-request', reviewer: 'user' });

        const other = await openFresh();
        if (other.status !== 'open') throw new Error('The second fixture session did not open');
        otherId = other.session.id;
        expect(otherId).not.toBe(id);
        const otherSnapshot = () =>
          invokeWindow<SessionSnapshot>(windowLabel, 'session_snapshot', { id: other.session.id });
        expect(await otherSnapshot()).toMatchObject({
          closed: false,
          turn: null,
          environment: { status: 'ready' },
        });
        await expect(footer).toHaveAttribute('data-session-id', id);

        await disconnectSession(null);
        await expectSettings({ full_access: false, approval_policy: 'on-request', reviewer: 'user' });
        await holdManualDisconnect(null, otherId);
        expect(model.requestCount()).toBe(2);
        await expect(input).toHaveValue('Unsent draft across the fixture outage');
        await reconnectSession(null);
        expect(await snapshot()).toMatchObject({ closed: false, turn: null, environment: { status: 'ready' } });
        expect(await otherSnapshot()).toMatchObject({
          closed: false,
          turn: null,
          environment: { status: 'ready' },
        });
        await expectSettings({ full_access: false, approval_policy: 'on-request', reviewer: 'user' });
        await expect(input).toHaveValue('Unsent draft across the fixture outage');
        const afterManualIdleHistory = await history(id);
        expect(afterManualIdleHistory.session.id).toBe(id);
        const afterManualIdleText = afterManualIdleHistory.turns.flatMap((turn) => turn.items.map((item) => item.text));
        expect(afterManualIdleText).toContain(nativeIoText.initial);
        expect(afterManualIdleText).toContain(activeReply);

        writeFileSync(path.join(ssh.workspace, 'manual-disconnect-marker.txt'), nativeIoText.manualMarker, {
          mode: 0o600,
        });
        await input.setValue('Keep model output flowing across a manual session pause.');
        await $('button[aria-label="Send message"]').click();
        await browser.waitUntil(async () => model.manualRequestReceived() && (await snapshot()).turn !== null, {
          timeout: 15000,
          timeoutMsg: 'The synthetic manual-pause turn did not become active.',
        });
        const manualTurnId = (await snapshot()).turn;
        if (!manualTurnId) throw new Error('Fixture turn was not active before manual disconnect');
        await disconnectSession(manualTurnId);
        model.sendManualCall();
        await expect($('.messages')).toHaveText(expect.stringContaining(nativeIoText.manualPartial), { wait: 10000 });
        await holdManualDisconnect(manualTurnId, otherId);
        await expect($('.messages')).not.toHaveText(expect.stringContaining(nativeIoText.manualMarker));
        await browser.saveScreenshot(artifactPath('manually-disconnected-session.png'));
        await reconnectSession(manualTurnId, true);
        await browser.waitUntil(
          async () => model.manualToolOutputOccurrences() === 1 && (await snapshot()).turn === null,
          {
            timeout: 35000,
            timeoutMsg: 'The queued marker command did not return after reconnect.',
          },
        );
        expect(model.manualToolOutputOccurrences()).toBe(1);
        expect(model.requestCount()).toBe(4);
        await expect($('.messages')).not.toHaveText(expect.stringContaining(nativeIoText.manualMarker));
        await expect($('.messages')).toHaveText(expect.stringContaining(nativeIoText.manualFinal), { wait: 10000 });
        const manualModelRequestCount = model.requestCount();
        const afterManualActiveHistory = await history(id);
        expect(afterManualActiveHistory.session.id).toBe(id);
        const completedManualTurn = afterManualActiveHistory.turns.find((turn) => turn.id === manualTurnId);
        if (!completedManualTurn) throw new Error('The manual probe left its original turn history');
        const afterManualActiveItems = completedManualTurn.items;
        const afterManualActiveText = afterManualActiveItems.map((item) => item.text);
        expect(afterManualActiveText).toContain(nativeIoText.manualPartial);
        expect(afterManualActiveText).toContain(nativeIoText.manualFinal);
        const manualCommands = afterManualActiveItems
          .flatMap((item) => (item.tool ? [item.tool] : []))
          .filter(
            (tool): tool is ToolItem =>
              tool.kind === 'commandExecution' && Boolean(tool.input?.includes('cat manual-disconnect-marker.txt')),
          );
        expect(manualCommands).toHaveLength(1);
        const manualCommandOutputs = await Promise.all(
          manualCommands.map(async (tool) => {
            if (!tool.output_source) return tool.output;
            const output = await invokeWindow<{ text: string; next_offset: number | null }>(
              windowLabel,
              'session_tool_output',
              { id, source: tool.output_source, offset: 0 },
            );
            expect(output.next_offset).toBeNull();
            return output.text;
          }),
        );
        expect(manualCommandOutputs.filter((output) => output === nativeIoText.manualMarker)).toHaveLength(1);

        // The final persisted session settings use a different reviewer from
        // the previous reconnect, making reopen prove the selected value stuck.
        await chooseReviewer('Auto-review');
        await expectSettings({ full_access: false, approval_policy: 'on-request', reviewer: 'auto_review' });

        const setMode = async (mode: 'sandboxed' | 'unrestricted') => {
          const report = await invokeWindow<ConfigReport>(windowLabel, 'server_config', { name: server });
          await invokeWindow(windowLabel, 'server_config', {
            name: server,
            updates: [['execution.mode', mode]],
            revision: report.saved_revision,
          });
        };
        await closeSelectedSession();
        await setMode('unrestricted');
        try {
          await resumeSelectedSession('Auto-review');
          await expectSettings({ full_access: false, approval_policy: 'on-request', reviewer: 'auto_review' });
          await expect($('.messages')).toHaveText(expect.stringContaining(nativeIoText.manualFinal));
          const reopenedHistory = await history(id);
          expect(reopenedHistory.session.id).toBe(id);
          const reopenedText = reopenedHistory.turns.flatMap((turn) => turn.items.map((item) => item.text));
          expect(reopenedText).toContain(nativeIoText.initial);
          expect(reopenedText).toContain(activeReply);
          expect(reopenedText).toContain(nativeIoText.manualPartial);
          expect(reopenedText).toContain(nativeIoText.manualFinal);
          expect(model.requestCount()).toBe(manualModelRequestCount);

          const fresh = await openFresh();
          if (fresh.status !== 'open') throw new Error('Unexpected trust prompt in fixture workspace');
          try {
            expect(fresh.settings).toMatchObject({
              full_access: true,
              approval_policy: 'on-request',
              reviewer: 'user',
            });
            expect(fresh.session.id).not.toBe(id);
          } finally {
            await invokeWindow(windowLabel, 'session_close', { id: fresh.session.id });
          }
          await $('textarea[aria-label="Message Codex"]').setValue('Continue the existing fixture conversation.');
          await $('button[aria-label="Send message"]').click();
          await expect($('.messages')).toHaveText(expect.stringContaining(nativeIoText.resumed), { wait: 15000 });
          await browser.waitUntil(
            async () => model.requestCount() === manualModelRequestCount + 1 && (await snapshot()).turn === null,
          );
          const afterContinuationHistory = await history(id);
          expect(afterContinuationHistory.session.id).toBe(id);
          expect(afterContinuationHistory.turns).toHaveLength(afterManualActiveHistory.turns.length + 1);

          await chooseFullAccess();
          const fullAccessSettings = {
            full_access: true,
            approval_policy: 'never',
            reviewer: 'auto_review',
          } as const;
          await expectSettings(fullAccessSettings);
          await disconnectSession(null);
          await expectSettings(fullAccessSettings);
          await reconnectSession(null);
          await expectSettings(fullAccessSettings);

          await closeSelectedSession();
          await resumeSelectedSession('Full Access');
          await expectSettings(fullAccessSettings);
          await expect($('.messages')).toHaveText(expect.stringContaining(nativeIoText.resumed));
          const fullAccessHistory = await history(id);
          expect(fullAccessHistory.session.id).toBe(id);
          expect(fullAccessHistory.turns.map((turn) => turn.id)).toEqual(
            afterContinuationHistory.turns.map((turn) => turn.id),
          );
          expect(model.requestCount()).toBe(manualModelRequestCount + 1);
        } finally {
          await setMode('sandboxed');
        }
      } finally {
        try {
          model.sendActiveDelta();
          model.finishActiveResponse();
          model.sendManualCall();
          if (id) await invokeWindow(windowLabel, 'session_close', { id });
          if (otherId) await invokeWindow(windowLabel, 'session_close', { id: otherId });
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
