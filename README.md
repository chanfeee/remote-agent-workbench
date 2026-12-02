English | [简体中文](README.zh-CN.md)

<p align="center">
  <img src="apps/desktop/src-tauri/icons/icon.png" width="96" alt="RAW logo">
</p>
<h1 align="center">RAW</h1>
<p align="center"><strong>Local Codex. Remote execution.</strong></p>
<p align="center">
  <a href="https://github.com/chanfeee/remote-agent-workbench/actions/workflows/check.yml"><img src="https://img.shields.io/github/actions/workflow/status/chanfeee/remote-agent-workbench/check.yml?branch=main&amp;event=push&amp;label=CI&amp;style=flat" height="20" alt="CI status"></a>
  <a href="https://github.com/chanfeee/remote-agent-workbench/releases/latest"><img src="https://img.shields.io/github/v/release/chanfeee/remote-agent-workbench?label=Release&amp;style=flat" height="20" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/chanfeee/remote-agent-workbench?label=License&amp;style=flat" height="20" alt="License"></a>
  <a href="#requirements"><img src="https://img.shields.io/badge/Platform-macOS%20ARM64%20%7C%20Windows%2011%20x64-555555?style=flat" height="20" alt="Platforms: macOS ARM64 and Windows 11 x64"></a>
</p>

RAW and the companion `remote-codex` CLI connect local Codex sessions
to remote development environments over SSH. Authentication and session history
remain local, while project files and command execution reside on the remote server.
Saved servers and sessions are shared between the desktop application and CLI.

<p align="center">
  <a href="https://github.com/chanfeee/remote-agent-workbench/releases">Download</a> ·
  <a href="#installation">Installation</a> ·
  <a href="#usage">Usage</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

## Features

See the [v0.9.1 changelog](CHANGELOG.md#v091---2026-12-03) for release details.

- **Workspaces and sessions.** Manage workspaces across multiple servers and edit saved servers in Desktop. Pin, search, fork, and export conversations. Opt in to atomically push or pull session history and reconnect imported sessions to local workspaces.
- **Codex composer.** Type `/` for commands available in the current chat, `$` for skills, or `@` to select files, agents, chats, and connected resources. Cloud chats, ChatGPT history, and Space references require a configured [desktop companion](apps/desktop/COMPOSER_HOST.md).
- **Files, search, Git, and terminals.** Edit and compare remote files, transfer folders, and search for files or text in a workspace. Browse Git Changes and open files from diffs. Open files outside a workspace on the same server, with access scoped to each file's parent directory. Use rich previews, attach files in the Composer, complete references with `@`, and search output in integrated remote terminals.
- **Background jobs, planning, and goals.** Use the persistent Jobs drawer to page through background jobs and cancel them. Choose the Fast service tier, set reasoning effort in Plan mode, route work to subagents, and approve file access while responses stream. Revise plans and continue persistent goals with optional token budgets.
- **Extensions, Skills, and MCP.** Discover remote Skills and scoped rules, and optionally sync local Codex Skills to a server. Layer MCP configuration from local, remote user, and workspace settings, with support for HTTP/SSE and stdio transports.
- **SSH, clusters, and reliability.** On macOS, use standard `~/.ssh/config` and SSH agent authentication with RAW-managed OpenSSH `ControlMaster` connections. Set environment passthrough presets for cluster workloads or configure Bubblewrap in Desktop. Shared cluster filesystems benefit from atomic deployment and host-local sockets and locks. RAW reconnects automatically, restores sessions after interruptions, and shows SSH diagnostics in the desktop status bar.
- **Localization.** Choose English or Simplified Chinese in **Settings → General → Language**.

<table align="center">
  <tr>
    <td width="50%" align="center" valign="top">
      <strong>Session</strong><br><br>
      <a href="assets/screenshots/session.png"><img src="assets/screenshots/session.png" width="480" alt="A development conversation with the file editor and terminal closed"></a>
    </td>
    <td width="50%" align="center" valign="top">
      <strong>Editor &amp; terminal</strong><br><br>
      <a href="assets/screenshots/development-workspace.png"><img src="assets/screenshots/development-workspace.png" width="480" alt="A development conversation alongside the Rust file editor and remote terminal"></a>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center" valign="top">
      <strong>Server home</strong><br><br>
      <a href="assets/screenshots/server-home.png"><img src="assets/screenshots/server-home.png" width="480" alt="Server home showing its workspaces and recent sessions"></a>
    </td>
    <td width="50%" align="center" valign="top">
      <strong>Add server</strong><br><br>
      <a href="assets/screenshots/add-server.png"><img src="assets/screenshots/add-server.png" width="480" alt="Add server form with a sample SSH address, port, and authentication options"></a>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center" valign="top">
      <strong>File transfers</strong><br><br>
      <a href="assets/screenshots/file-transfers.png"><img src="assets/screenshots/file-transfers.png" width="480" alt="File transfer panel with sample uploads, downloads, progress, and completed transfers"></a>
    </td>
    <td width="50%" align="center" valign="top">
      <strong>Settings</strong><br><br>
      <a href="assets/screenshots/settings.png"><img src="assets/screenshots/settings.png" width="480" alt="General settings for appearance and conversation usage indicators"></a>
    </td>
  </tr>
</table>

## Installation

### Requirements

| Component | Supported environment |
| --- | --- |
| Local platform | macOS on Apple Silicon (macOS 13+ for the app) or Windows 11 x64 |
| Remote server | Linux x86_64 with SSH access and a writable home directory |
| Codex CLI | Installed locally |

### Prebuilt binaries

Get the latest release from [GitHub Releases](https://github.com/chanfeee/remote-agent-workbench/releases).

Starting with v0.9.1, official desktop and CLI downloads support Apple Silicon Macs and Windows 11 x64.

#### macOS desktop app

Download [remote-codex-app-macos-arm64.dmg](https://github.com/chanfeee/remote-agent-workbench/releases/latest/download/remote-codex-app-macos-arm64.dmg),
open it, and drag **RAW** into **Applications**.

#### macOS CLI

Download [remote-codex-cli-macos-arm64.tar.gz](https://github.com/chanfeee/remote-agent-workbench/releases/latest/download/remote-codex-cli-macos-arm64.tar.gz).
Alternatively, use `wget`:

```sh
wget -O remote-codex-cli-macos-arm64.tar.gz \
  https://github.com/chanfeee/remote-agent-workbench/releases/latest/download/remote-codex-cli-macos-arm64.tar.gz
```

In the download directory, extract and install:

```sh
tar -xzf remote-codex-cli-macos-arm64.tar.gz
mkdir -p "$HOME/.local/bin"
install -m 755 remote-codex "$HOME/.local/bin/remote-codex"
```

If `~/.local/bin` is not on PATH, add this line to `~/.zshrc` and open a new terminal:

```sh
export PATH="$HOME/.local/bin:$PATH"
```

#### Windows desktop app and CLI

Download the [Windows x64 desktop installer](https://github.com/chanfeee/remote-agent-workbench/releases/latest/download/remote-codex-app-windows-x64.exe) or the [Windows x64 CLI archive](https://github.com/chanfeee/remote-agent-workbench/releases/latest/download/remote-codex-cli-windows-x64.zip).

Windows uses native `russh` by default. To use the built-in Windows OpenSSH client (`ssh.exe`), enable the Windows OpenSSH Client optional feature and select **Windows OpenSSH (ssh.exe)** in the server settings or set `ssh.windows_transport=openssh`.

### Build from source

See the [source build instructions](CONTRIBUTING.md#build-from-source).

### Prepare local Codex

Reuse an existing Codex installation, or follow its
[official installation instructions](https://github.com/openai/codex#quickstart).
With npm:

```sh
npm install -g @openai/codex
codex --version
```

Make `codex` available on PATH. If authentication is required, sign in using either:

- **Desktop:** open **Settings → Codex → Sign in with ChatGPT**.
- **CLI:** run `codex login`.

If the desktop app does not detect Codex, enter its absolute path under
**Settings → Codex → Codex executable** and select **Use this installation**.

## Usage

### Desktop app

1. Click **Add server** and enter the SSH connection details.
2. Right-click the server in the sidebar, choose **Add workspace**, and select a remote project directory.
3. Double-click the workspace, click **New session**, and send your first message.

To resume a conversation, click its session in the sidebar.

In an open conversation, **Disconnect session** in the status bar detaches its remote execution connection. The conversation stays open and can still receive model output. Running remote commands are subject to the server's disconnect policy. Choose **Reconnect session** to restore execution for the same conversation.

When an SSH alias reconnects to another cluster node, RAW tries a separate connection through the same alias to find the original execution. If that probe also misses, open **Jobs** in the status bar to check existing work and its output. **Retry** checks the original execution again and keeps the current conversation. If an alert says earlier events are unavailable or the local connection closed before reattachment, check Jobs and its output before reopening the conversation. If the alias repeatedly reaches a different node, use your cluster’s supported SSH configuration to point the alias at the original node. RAW shows node names when available.

### CLI

Add a server and start a session, replacing the example host and workspace path:

```sh
remote-codex server add -n dev --addr developer@dev.example -p 22
remote-codex -n dev --path /workspace/project
```

Omit `--path` to select a directory interactively. Starting or resuming a session
automatically connects to its server.

| Operation | Command |
| --- | --- |
| List servers | `remote-codex server list` |
| Browse sessions | `remote-codex resume --all` |
| Browse sessions on a server | `remote-codex resume -n dev --all` |
| Resume a session | `remote-codex resume SESSION_ID` |
| Open a remote shell | `remote-codex shell -n dev` |
| Remove a saved server | `remote-codex server remove dev` |

Removing a saved server preserves remote files and local Codex history.
Run `remote-codex --help` for additional options.

## Configuration

**Server settings.** Configuration is stored per server. View its settings with:

```sh
remote-codex config list -n dev
```

Configure SSH hosts and identity files in your SSH config. Leave **Port** blank
in Desktop or omit CLI `--port` to use the configured port. The CLI can save
an SSH password with `remote-codex server auth -n dev`. Desktop asks for a
password when SSH requires one. Server proxy settings apply to remote commands.
Local Codex uses the local network configuration.

**Remote Codex executable.** Reuse an existing installation by setting an absolute
path on the remote server. In the desktop app, use **Remote Codex executable**
in **Add server** or **Server settings**. In the CLI:

```sh
# Set the path before the first connection and package setup.
remote-codex server add -n dev --addr developer@dev.example --remote-codex /shared/bin/codex

# Change the path for an existing server, or restore automatic installation.
remote-codex config set execution.codex_path /shared/bin/codex -n dev
remote-codex config unset execution.codex_path -n dev
```

Use the same Codex CLI version on both machines. Remote Codex checks the selected
executable on server setup and session startup. It adds the executable's directory
to the front of the remote PATH so launchers can find tools installed alongside them.
An unusable path or version mismatch
stops startup. Changing the path takes effect the next time you open a session.
The Remote Codex service still handles the SSH session, files, and execution.

Each new remote Codex executor defaults to four Tokio worker threads. To change
the worker count for a particular server, run
`remote-codex config set env.TOKIO_WORKER_THREADS 6 -n dev` before opening a new
execution channel. Codex may also create threads outside the worker pool.

**Remote service data directory.** When the remote home is on a network
filesystem, select a private directory on the SSH host's local disk in
**Add server** or **Server settings**. The service keeps its SQLite WAL database
there. Use a fixed SSH hostname so reconnects reach the same disk. Choose the
directory before the first successful connection. For an initialized server,
create a separate profile to use a different location. Temporary locations
are subject to the host's cleanup policy.

```sh
remote-codex server add -n dev --addr developer@login-node.example \
  --service-data-dir /var/tmp/remote-codex-developer
remote-codex config set service.data_dir /var/tmp/remote-codex-developer -n dev
```

**Skills and MCP.** Local Skill resources stay on the local machine by default.
In the desktop app, use **Settings → Extensions** to choose which enabled local
MCP servers and Skills are available in App sessions. `remote-workbench` starts
unchecked. Changes apply when you reopen a session and leave the local Codex
configuration file intact.
To copy enabled Skill resources for new sessions on a specific server, turn on
**Sync local Codex Skills to this server** in its settings or run
`remote-codex config set skills.sync true -n dev`. Install any required Skill
dependencies separately. Locally configured MCP servers run
locally. Remote project stdio MCP servers run on the server after explicit trust
and can be managed under **Settings → MCP**.

## FAQ

### Does the server need a separate Codex installation or login?

By default, Remote Codex installs a verified execution package matching the local
Codex version. You can also configure an existing executable on the server.
Login is handled locally. If the local version is incompatible
or its official execution package is unavailable, Remote Codex reports an error.

### Where is data stored?

- **Codex history:** `~/.codex` by default, or the directory specified by `CODEX_HOME`. Codex manages its own login credentials locally.
- **Saved servers, workspace and session indexes, and caches:** `~/Library/Application Support/remote-codex` on macOS or `%LOCALAPPDATA%\remote-codex` on Windows, unless a custom data directory is configured.
- **Saved SSH passwords.** The CLI command `remote-codex server auth` saves SSH passwords in macOS Keychain or Windows Credential Manager. Desktop prompts interactively when SSH requires a password and never reads or saves SSH passwords in either credential store.

Project files are accessed on the remote server. Conversation history can include
remote file contents and command output; local history is not limited to chat text.

### What happens when the connection drops?

Submitted remote commands continue running by default. While the local client
remains open, RAW retries the connection and checks interrupted work before
continuing. Closing the client stops further AI scheduling. After a server reboot,
the session can be restored, but the original running processes cannot survive.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for source builds, development setup, project
structure, and validation. Report reproducible problems through
[Issues](https://github.com/chanfeee/remote-agent-workbench/issues) and submit changes through
[Pull requests](https://github.com/chanfeee/remote-agent-workbench/pulls).

## License

[MIT](LICENSE). Third-party dependencies retain their own licenses.
