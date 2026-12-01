import { $, expect } from '@wdio/globals';
import { spawn, spawnSync, type ChildProcess } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import type { FileContext } from '../src/bridge/files';
import type { TextFile } from '../src/bridge/types';
import { closeContentTestWindow } from './content-windows';
import { invokeWindow } from './invoke';
import { loopbackSsh } from './loopback-ssh';
import { newSession } from './navigation-controls';
import { composerAcceptance, prepareComposer, verifyComposerRequests } from './composer-acceptance';
import { shellCommandDiffs } from './shell-command-diffs';
import { prepareWorktreeFixture, worktreeAcceptance } from './worktree-acceptance';

const server = 'Fixture Shell Diff';
const run = process.env.REMOTE_CODEX_E2E_RUN!;
let ssh: Awaited<ReturnType<typeof loopbackSsh>> | undefined;
let model: ChildProcess | undefined;
let workspaceRoot: string | undefined;
let workspace: FileContext | undefined;
let windowLabel: string | undefined;
let session: string | undefined;
let mainWindow: string | undefined;
let worktreeParent: string | undefined;
let modelOutput = '';

async function startModelFixture(workspacePath: string) {
  const binary = fileURLToPath(
    new URL('../../../.artifacts/test/desktop-e2e/cargo/debug/desktop-fixture', import.meta.url),
  );
  if (!existsSync(binary))
    throw new Error('Build the isolated desktop fixture with REMOTE_CODEX_E2E_SHELL_DIFFS=1 npm run build:e2e.');
  const codexHome = path.join(run, 'fixture-ssh', 'codex');
  mkdirSync(codexHome, { recursive: true, mode: 0o700 });
  const processHandle = spawn(binary, [], {
    env: {
      ...process.env,
      REMOTE_CODEX_E2E_SHELL_DIFFS: '1',
      REMOTE_CODEX_E2E_WORKSPACE: workspacePath,
      REMOTE_CODEX_E2E_REMOTE_CODEX_HOME: codexHome,
      REMOTE_CODEX_E2E_REQUESTS: path.join(run, 'shell-diff-model-requests.json'),
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  model = processHandle;
  await new Promise<void>((resolve, reject) => {
    let ready = false;
    const timeout = setTimeout(
      () => reject(new Error(`Shell diff model fixture did not start: ${modelOutput}`)),
      15000,
    );
    processHandle.stdout!.on('data', (chunk: Buffer) => {
      modelOutput += chunk.toString();
      if (!ready && modelOutput.split(/\r?\n/).includes('ready')) {
        ready = true;
        clearTimeout(timeout);
        resolve();
      }
    });
    processHandle.stderr!.on('data', (chunk: Buffer) => {
      modelOutput += chunk.toString();
    });
    processHandle.once('error', (error) => {
      clearTimeout(timeout);
      reject(error);
    });
    processHandle.once('exit', (code) => {
      if (ready) return;
      clearTimeout(timeout);
      reject(new Error(`Shell diff model fixture exited before ready (${code}): ${modelOutput}`));
    });
  });
}

async function stopModelFixture() {
  if (!model || model.exitCode !== null || model.signalCode !== null) return;
  const exited = once(model, 'exit');
  model.kill('SIGINT');
  const timeout = new Promise<false>((resolve) => setTimeout(() => resolve(false), 5000));
  if (!(await Promise.race([exited.then(() => true), timeout]))) {
    model.kill('SIGKILL');
    await exited;
  }
}

const composerMode = process.env.REMOTE_CODEX_E2E_COMPOSER === '1';
describe('Agent in the isolated RAW desktop', () => {
  before(async () => {
    if (process.platform !== 'darwin') throw new Error('The isolated Shell diff fixture currently requires macOS.');
    const codex = process.env.REMOTE_CODEX_E2E_CODEX;
    if (!run) throw new Error('WebdriverIO did not initialize the isolated E2E run directory.');
    if (!codex) throw new Error('Set REMOTE_CODEX_E2E_CODEX to the test Codex CLI binary.');
    await $('button=Settings').waitForDisplayed();
    mainWindow = await browser.getWindowHandle();

    workspaceRoot = mkdtempSync('/private/tmp/remote-codex-shell-diff-');
    const workspacePath = path.join(workspaceRoot, 'workspace');
    mkdirSync(workspacePath, { recursive: true, mode: 0o700 });
    writeFileSync(path.join(workspacePath, 'shell-redirection.txt'), 'old line\n');
    const git = spawnSync('git', ['-C', workspacePath, 'rev-parse', '--is-inside-work-tree'], { encoding: 'utf8' });
    if (git.error) throw git.error;
    expect(git.status).not.toBeNull();
    expect(git.status).not.toBe(0);
    expect(git.stderr).toContain('not a git repository');
    const python = spawnSync('python3', ['--version'], { encoding: 'utf8' });
    if (python.error) throw python.error;
    expect(python.status).toBe(0);

    if (composerMode) prepareComposer(path.join(run, 'codex'));
    await startModelFixture(workspacePath);
    ssh = await loopbackSsh(run, workspacePath);
    if (composerMode) {
      worktreeParent = path.join(workspaceRoot, 'worktrees');
      prepareWorktreeFixture(workspacePath, worktreeParent);
    }
    await invokeWindow('main', 'plugin:desktop-fixtures|register_ssh', { address: ssh.address, name: server });
    await invokeWindow('main', 'native_select', { path: codex });
    const opened = await invokeWindow<{ id: string; server: string; path: string }>('main', 'workspace_open', {
      operationId: crypto.randomUUID(),
      server,
      path: workspacePath,
    });
    expect(opened).toMatchObject({ server, path: workspacePath });
    windowLabel = await invokeWindow<string>('main', 'new_window', {
      target: { kind: 'workspace', server, path: workspacePath },
    });
    await browser.switchToWindow(windowLabel);
    await $('.file-row[data-path="shell-redirection.txt"]').waitForDisplayed();
    workspace = await invokeWindow<FileContext>(windowLabel, 'file_context_open', {
      operationId: crypto.randomUUID(),
      server,
      path: workspacePath,
    });
    await newSession();
  });

  after(async () => {
    try {
      if (session && windowLabel) await invokeWindow(windowLabel, 'session_close', { id: session }).catch(() => {});
      if (windowLabel && (await browser.getWindowHandles()).includes(windowLabel))
        await closeContentTestWindow(windowLabel);
      if (mainWindow && (await browser.getWindowHandles()).includes(mainWindow))
        await browser.switchToWindow(mainWindow);
      await ssh?.cleanup();
    } finally {
      try {
        await stopModelFixture();
      } finally {
        if (workspaceRoot) rmSync(workspaceRoot, { recursive: true, force: true });
      }
    }
  });

  if (composerMode) {
    it('runs Codex commands and resolves selected mentions in the isolated desktop', async function () {
      this.timeout(120000);
      session = await composerAcceptance();
      if (!session || !workspace || !worktreeParent) throw new Error('The worktree E2E fixture was not initialized.');
      await worktreeAcceptance(server, session, workspace.path, worktreeParent);
      await stopModelFixture();
      verifyComposerRequests(path.join(run, 'shell-diff-model-requests.json'));
    });
    return;
  }
  it('captures separate Shell diffs, labels their source and restores them from history', async function () {
    this.timeout(120000);
    if (!workspace || !windowLabel) throw new Error('Shell diff fixture was not initialized.');
    const invoke = <T>(command: string, args: Record<string, unknown> = {}) =>
      invokeWindow<T>(windowLabel!, command, args);
    session = await shellCommandDiffs(invoke, workspace.id);
    expect(
      (await invokeWindow<TextFile>(windowLabel, 'file_read', { context: workspace.id, path: 'shell-redirection.txt' }))
        .text,
    ).toBe('new line\n');
    expect(
      (await invokeWindow<TextFile>(windowLabel, 'file_read', { context: workspace.id, path: 'computed-42.txt' })).text,
    ).toBe('computed content\n');
  });
});
