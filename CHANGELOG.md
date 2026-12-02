# Changelog

## [v0.9.1] - 2026-12-03

The official desktop and CLI releases now cover Apple Silicon Macs and Windows 11 x64.

### Features

- Sync sessions across devices with a batch action for safe changes. Review divergent histories and back up the local copy before replacing it. Push and import recheck for conflicts when a session changes during sync.
- Open Workspace Search results at the matching line and column, including in an already open editor. Git Changes shows the active workspace and any repository override, and detached worktree creation reports the destination, source, and commit.
- Fold agent activity and consecutive commands into concise, expandable summaries in the style of ChatGPT. Load archived command output on demand, and keep final conclusions visible.
- Open the Jobs drawer directly from a conversation with the list filtered to that session.

### SSH & Desktop

- Keep native `russh` as the default on Windows and offer per-server opt-in to the Windows OpenSSH client (`ssh.exe`) for SSH Agent, Kerberos, and advanced SSH configuration. Improve diagnostics for expired Kerberos tickets and reconnecting after renewal.
- Hide the ChatGPT sign-in prompt after a successful login and synchronize account state across desktop windows.
- Build and publish Windows 11 x64 installers, CLI archives, and updater assets through the release workflow. Improve Windows path and font handling and WebView2 chat scrolling and resizing.

### Performance & Reliability

- Recover stale session-sync fallback locks after a crash while protecting live locks during concurrent recovery.
- Reduce peak memory during session sync, release oversized protocol buffers after use, and keep service updates responsive during active syncs.
- Update chat history incrementally, defer split-diff work until it is needed, and offer compact diff layouts that scroll more smoothly.

## [v0.9.0] - 2026-11-29

Desktop and CLI downloads are available for Apple Silicon Macs. Windows remains experimental.

### Features

- Added Simplified Chinese localization to the desktop app.
- Added rich previews, Composer attachments and `@` completion, and session pinning, search, forking, and export.
- Added opt-in session synchronization to push and pull session history atomically and reconnect imported sessions to local workspaces.
- Added a persistent Jobs drawer with pagination and cancellation for background jobs.
- Added remote skill discovery, scoped rules, and layered MCP routing with HTTP and SSE support.
- Added workspace file and text search, a Git Changes view with diffs that open files, recursive deletion, and refresh when remote files change.
- Enabled opening files outside a workspace on the same server, with file access scoped to each opened file’s parent directory.
- Added Fast service tier, session summaries, plan-mode reasoning effort, subagent routing, and file access approvals during streaming.
- Added search within terminal output and improved terminal keyboard shortcuts.

### SSH & Remote Deployment

- Edit saved servers from Desktop. SSH keys and ports now follow SSH configuration, and Desktop prompts for passwords when SSH requires them. The CLI still supports saving SSH passwords.
- Improved SSH host-key and credential verification, passphrase prompts, and keyboard-interactive authentication.
- Show SSH connection diagnostics in the desktop status bar and surface remote deployment and service startup failures.
- Reuse SSH connections, limit concurrent connection attempts, and redeploy missing services automatically.
- Improved deployments on shared cluster filesystems with atomic installation publishing, host-local service sockets and locks, and SQLite dotfile locking where needed.
- Improved upgrades from older services. Idle upgrades preserve work on peer nodes and avoid interrupting active uploads or executions.
- Added environment passthrough presets for cluster workloads, a Bubblewrap configuration UI, and remote hostname display. Remote configuration and skill discovery now follow symlinks.

### Performance & Reliability

- Load the editor on demand and keep its internals together to reduce initial desktop loading work.
- Keep session activation responsive with ordered event batches and a stream handshake. Render Markdown incrementally and preserve scroll position as responses stream.
- Reuse the live Codex App Server for history and output, improve history paging, and bound background usage scans.
- Improve remote file reads, reduce execution database transactions, and apply background job retention.
- Recover interrupted clustered executions and session publication, preserve live sessions through unrelated action failures, and refresh server handles after remote identity changes.
- Harden session sync, workspace file operations, attachment validation, and desktop job polling.
