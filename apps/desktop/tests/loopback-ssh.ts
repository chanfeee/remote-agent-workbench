import { spawn, execFileSync, type ChildProcess } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { createWriteStream, existsSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { connect, createServer, type Server, type Socket } from 'node:net';
import path from 'node:path';
import { setTimeout } from 'node:timers/promises';
import { artifactPath } from './e2e-artifacts';

async function listen(server: Server) {
  await new Promise<void>((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      server.off('error', reject);
      resolve();
    });
  });
  const address = server.address();
  if (!address || typeof address === 'string') throw new Error('Loopback port unavailable');
  return address.port;
}

async function close(server: Server) {
  if (server.listening) await new Promise<void>((resolve) => server.close(() => resolve()));
}

async function stop(child?: ChildProcess) {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  const ended = once(child, 'exit');
  child.kill();
  const timeout = setTimeout(3000, false, { ref: false });
  if (!(await Promise.race([ended.then(() => true), timeout]))) {
    child.kill('SIGKILL');
    await ended;
  }
}

export async function loopbackSsh(run: string, workspacePath?: string) {
  const root = path.join(run, 'fixture-ssh');
  const workspace = workspacePath ?? path.join(root, 'workspace');
  const serviceState = path.join(root, 'service');
  const remoteHome = path.join(root, 'home');
  const codexHome = path.join(root, 'codex');
  mkdirSync(path.join(workspace, 'incoming'), { recursive: true, mode: 0o700 });
  mkdirSync(serviceState, { mode: 0o700 });
  mkdirSync(remoteHome, { mode: 0o700 });
  writeFileSync(path.join(workspace, 'first.txt'), 'first fixture\n');
  const passphrase = 'fixture-passphrase';
  for (const key of ['host', 'client', 'client-locked']) {
    execFileSync('/usr/bin/ssh-keygen', [
      '-q',
      '-t',
      'ed25519',
      '-N',
      key === 'client-locked' ? passphrase : '',
      '-C',
      'raw-desktop-e2e',
      '-f',
      path.join(root, key),
    ]);
  }
  const reserved = createServer();
  const serverPort = await listen(reserved);
  await close(reserved);
  const authorized = path.join(root, 'authorized_keys');
  const keys = ['client', 'client-locked'].map(
    (key) => 'restrict ' + readFileSync(path.join(root, `${key}.pub`), 'utf8'),
  );
  writeFileSync(authorized, keys.join(''), { mode: 0o600 });
  const config = path.join(root, 'sshd_config');
  // The Codex npm launcher resolves Node through the SSH session's PATH.
  const sshPath = `${path.dirname(process.execPath)}:/usr/bin:/bin:/usr/sbin:/sbin`;
  writeFileSync(
    config,
    [
      `Port ${serverPort}`,
      'ListenAddress 127.0.0.1',
      `HostKey "${path.join(root, 'host')}"`,
      `PidFile "${path.join(root, 'sshd.pid')}"`,
      `AuthorizedKeysFile "${authorized}"`,
      'StrictModes no',
      'UsePAM no',
      'PasswordAuthentication no',
      'KbdInteractiveAuthentication no',
      'PrintMotd no',
      'DisableForwarding yes',
      'PermitTTY no',
      `SetEnv ZDOTDIR=${root} CODEX_HOME=${codexHome} "PATH=${sshPath}"`,
    ].join('\n') + '\n',
    { mode: 0o600 },
  );
  const sockets = new Set<Socket>();
  let online = true;
  let connections = 0;
  const forward = (client: Socket) => {
    client.on('error', () => {});
    if (!online) return client.destroy();
    connections++;
    const server = connect(serverPort, '127.0.0.1');
    sockets.add(client);
    client.on('close', () => {
      sockets.delete(client);
      server.destroy();
    });
    server.on('error', () => client.destroy());
    server.on('close', () => client.destroy());
    client.pipe(server).pipe(client);
  };
  const proxy = createServer(forward);
  const promptProxy = createServer(forward);
  let daemon: ChildProcess | undefined;
  let service: ChildProcess | undefined;
  const cleanup = async () => {
    for (const socket of sockets) socket.destroy();
    await Promise.all([close(proxy), close(promptProxy)]);
    await stop(daemon);
    await stop(service);
  };
  try {
    const port = await listen(proxy);
    const promptPort = await listen(promptProxy);
    const address = 'fixture.invalid';
    const promptAddress = 'locked.fixture.invalid';
    const sshProfile = path.join(process.env.REMOTE_CODEX_SSH_HOME!, '.ssh');
    writeFileSync(
      path.join(sshProfile, 'config'),
      [
        'Host ' + address,
        '  HostName 127.0.0.1',
        '  Port ' + port,
        '  IdentityFile "' + path.join(root, 'client') + '"',
        'Host ' + promptAddress,
        '  HostName 127.0.0.1',
        '  Port ' + promptPort,
        '  IdentityFile "' + path.join(root, 'client-locked') + '"',
        '',
      ].join('\n'),
      { mode: 0o600 },
    );
    const knownHosts = path.join(sshProfile, 'known_hosts');
    const hostKey = readFileSync(path.join(root, 'host.pub'), 'utf8');
    writeFileSync(knownHosts, `[127.0.0.1]:${port} ${hostKey}`, { flag: 'a', mode: 0o600 });
    daemon = spawn('/usr/sbin/sshd', ['-D', '-e', '-f', config], { stdio: ['ignore', 'ignore', 'pipe'] });
    const sshLog = createWriteStream(artifactPath('fixture-sshd.log'));
    daemon.stderr!.pipe(sshLog);
    const serviceBinary = new URL(
      '../../../.artifacts/test/desktop-e2e/cargo/debug/remote-codex-server',
      import.meta.url,
    );
    service = spawn(serviceBinary.pathname, ['--state', serviceState, 'serve'], {
      env: { ...process.env, HOME: remoteHome, CODEX_HOME: codexHome },
      stdio: ['ignore', 'ignore', 'pipe'],
    });
    service.stderr!.pipe(createWriteStream(artifactPath('fixture-service.log')));
    const hash = createHash('sha256').update(realpathSync(serviceState)).digest('hex').slice(0, 24);
    const socket = `/tmp/remote-codex-${process.geteuid!()}/${hash}.sock`;
    const deadline = Date.now() + 10000;
    while (!existsSync(socket) || !existsSync(path.join(root, 'sshd.pid'))) {
      if (Date.now() > deadline || daemon.exitCode !== null || service.exitCode !== null)
        throw new Error('Loopback fixture startup failed. See fixture-sshd.log and fixture-service.log.');
      await setTimeout(50);
    }
    return {
      workspace,
      address,
      promptAddress,
      passphrase,
      connections: () => connections,
      disconnect: () => {
        online = false;
        for (const socket of sockets) socket.destroy();
      },
      reconnect: () => {
        online = true;
      },
      cleanup,
    };
  } catch (error) {
    await cleanup();
    throw error;
  }
}
