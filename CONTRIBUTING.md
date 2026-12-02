# Contributing to RAW

For release downloads and usage, see the [README](README.md#installation).
This guide covers building and testing the source checkout.

## Build from source

Local CLI and desktop builds target macOS on Apple Silicon and Windows 11 x64. Both embed a Linux
x86_64 execution service, which must be built first.

### macOS dependencies

- Git and Xcode Command Line Tools.
- Rust through rustup; `rust-toolchain.toml` selects the project toolchain.
- Zig 0.14.1 and cargo-zigbuild 0.23.4 for cross-compiling the Linux service.
- Node.js 24 and npm for the desktop application only.

Install Zig using the [official downloads](https://ziglang.org/download/), and make
`zig` available on PATH. Clone the repository:

```sh
git clone https://github.com/chanfeee/remote-agent-workbench.git
cd remote-agent-workbench
```

Run subsequent commands from the repository root so rustup uses the selected
project toolchain. Prepare cross-compilation:

```sh
rustup target add x86_64-unknown-linux-musl
cargo install cargo-zigbuild --version 0.23.4 --locked
```

### Remote execution service and CLI

```sh
cargo zigbuild --release --locked -p remote-codex-server --target x86_64-unknown-linux-musl
cargo build --release --locked -p remote-codex
./target/release/remote-codex --help
```

The CLI embeds the service from
`target/x86_64-unknown-linux-musl/release/remote-codex-server`. For a custom target
directory or a separately built service, set `REMOTE_CODEX_SERVER_ARTIFACT` to its
absolute path before building the CLI or desktop application. Rebuild the local
application after changing the service.

### Desktop application

After building the execution service:

```sh
npm ci --prefix apps/desktop
npm --prefix apps/desktop run tauri -- build --bundles app,dmg
```

The application is written to `target/release/bundle/macos/RAW.app` and the
DMG to `target/release/bundle/dmg/`. Configure a signing identity in the build
environment for release distribution; local builds can use ad-hoc signing.

### Windows builds

Install Git, the Rust x64 MSVC toolchain through rustup, and Visual Studio Build Tools with
the Desktop development with C++ workload. Install Node.js 24 and npm for the desktop application.
Use a Linux x86_64 execution service built from the same revision. To build it in an x86_64 Ubuntu
checkout, install `musl-tools` and use the pinned Rust toolchain:

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --release --locked -p remote-codex-server --target x86_64-unknown-linux-musl
```

Run these commands in PowerShell from the Windows checkout. Set the service path to the Linux
binary, or omit the variable if the binary is already at the default path described above:

```powershell
$env:REMOTE_CODEX_SERVER_ARTIFACT = 'C:\build\remote-codex-server'
cargo build --release --locked -p remote-codex
./target/release/remote-codex.exe --help
npm ci --prefix apps/desktop
npm --prefix apps/desktop run tauri -- build --bundles nsis
```

The CLI is `target/release/remote-codex.exe`. The per-user installer is in `target/release/bundle/nsis`.
Windows CI checks native compilation and isolated UI fixtures. Windows 11 device acceptance remains
required for terminal interaction, credential storage, SSH recovery, and installer updates.

## Development

Start RAW Dev after preparing the service:

```sh
npm --prefix apps/desktop run dev:app
```

RAW Dev uses application identifier `dev.remotecodex.desktop.dev`. By default,
its database, desktop preferences, and Codex home live under
`.artifacts/dev/profile/`. Set `REMOTE_CODEX_DEV_PROFILE_DIR` when a run needs a
separate profile directory. RAW Dev also scopes remembered Git repositories to
that custom profile. The launcher applies the selected profile when running
`npm --prefix apps/desktop run tauri -- dev`. Release builds use the application
identifier and defaults in `tauri.conf.json`.

Use these files for development configuration under `.artifacts/dev/profile/`:

| File | Purpose |
| --- | --- |
| `codex/config.toml` | Codex models, providers and MCP settings for RAW Dev |
| `.ssh/config` | SSH aliases when `REMOTE_CODEX_SSH_HOME` explicitly points to this profile |
| `.ssh/known_hosts` | Host keys for that optional SSH profile |
| `frontend/.env.local` | Local Vite settings for RAW Dev |

RAW Dev keeps its application data separate while using the current user's
OpenSSH configuration, known-hosts file, and authentication environment. SSH
aliases and `IdentityFile` settings therefore work the same way as they do in
the terminal. When RAW Dev starts from a terminal, it inherits that process's
`SSH_AUTH_SOCK` and Kerberos cache variables. The launcher still clears Vite
overrides and inherited OpenAI and Codex API key and endpoint variables.
Set `REMOTE_CODEX_SSH_HOME` explicitly to use the optional development SSH
profile instead of the terminal's default OpenSSH profile.

Keep shared connection, configuration and session behavior in the Rust client.
Presentation belongs in the CLI or desktop frontend.

| Location | Responsibility |
| --- | --- |
| `crates/client` | Shared application services, SSH, storage and recovery |
| `crates/cli` | Commands and terminal interface |
| `crates/codex-adapter` | Native Codex protocol integration |
| `crates/server` | Remote execution service |
| `crates/core`, `crates/protocol`, `crates/transfer` | Shared types, protocol and transfers |
| `crates/test-support` | Shared fixtures and native/SSH acceptance programs |
| `apps/desktop` | Tauri backend and React frontend |
| `tests` | Repository architecture checks |

### Build and test outputs

| Location | Contents |
| --- | --- |
| `target/` | Product Cargo builds, bundled installers, and the production frontend in `desktop-frontend/` |
| `.artifacts/dev/cargo/` | RAW Dev binary and incremental build cache |
| `.artifacts/dev/profile/` | RAW Dev database, desktop preferences, and Codex home |
| `.artifacts/test/rust/` | Rust test binaries and compilation cache from `cargo clippy-isolated` and `cargo test-isolated` |
| `.artifacts/test/desktop-unit/` | Desktop unit test cache |
| `.artifacts/test/desktop-browser/` | Headless Chromium, browser test cache, JUnit results, and failure screenshots |
| `.artifacts/test/desktop-e2e/frontend/` and `cargo/` | E2E frontend fixtures and the WebDriver-enabled application |
| `.artifacts/test/desktop-e2e/runs/run-*/` | Per-run test state and `reports/` with logs, screenshots, and JSON results |

Git ignores these output directories. Keep frontend E2E fixtures in
`apps/desktop/tests`; co-located unit tests use `*.test.ts` or `*.test.tsx`.
Tauri manages shared local schemas under `apps/desktop/src-tauri/gen/` and
regenerates command permission definitions under `permissions/autogenerated/`.
Native builds serialize this metadata step.

### Experimental agent workspace reads

Set `REMOTE_CODEX_EXPERIMENTAL_WORKSPACE_READ=1` in a new RAW development
process and open a new regular chat in a project directory such as a
subdirectory of the remote home. The experiment requires Codex
`0.172.0` or `0.171.0-alpha.13.2` and a Linux RAW execution service advertising
`agent-workspace-read-v1` with kernel `openat2` support.
The model sees `read_workspace_file` in the `mcp__raw_agent_workspace`
namespace. Pass a known workspace-relative path and optional inclusive,
1-based line bounds. The default Workspace Write sandbox can provide the
required read grant. Calls under Full Access or a sandbox with deny rules
return a permission error. Chats rooted at the remote home or filesystem
root open with ordinary MCP settings.

A connection reattach keeps the existing helper. An automatic engine rebuild
within the same RAW process requests a fresh helper for the same chat ID if
the prior generation had the experiment enabled. Reopening a saved chat and
forking or opening a side chat use ordinary MCP settings.

## Validation

Run checks appropriate to the change. Add focused tests for observable behavior;
avoid tests that merely repeat implementation details.

### Rust

```sh
cargo fmt --all --check
cargo clippy-isolated --workspace --exclude remote-codex-desktop --all-targets --locked -- -D warnings
cargo test-isolated --workspace --exclude remote-codex-desktop --all-targets --locked
python3 tests/architecture.py
```

The architecture check requires Python 3. Product builds do not require Python.
For desktop backend changes, prepare the service and run the Cargo checks without
`--exclude remote-codex-desktop`.

### Desktop frontend

```sh
npm run check:frontend --prefix apps/desktop
```

This covers formatting, types, tests and the production frontend build.

### Desktop frontend interactions

```sh
npm --prefix apps/desktop run test:browser:install
npm --prefix apps/desktop run test:browser
```

The `frontend` CI job runs these tests on Linux with headless Chromium. The
Vitest browser configuration uses temporary browser contexts and test fixtures.
Browser installation, cache and reports are under `.artifacts/test/desktop-browser/`.
On Linux, pass `-- --with-deps` to the browser install script to install Chromium's system dependencies.

### Desktop end-to-end tests

Prepare the Linux execution service and install desktop dependencies as in the
product build. Then run:

```sh
npm --prefix apps/desktop run build:e2e
npm --prefix apps/desktop run test:e2e
```

The runner launches RAW Test with its own application identifier and fresh
session, preferences, Codex and SSH state. Reports and the SSH service logs
are under `.artifacts/test/desktop-e2e/runs/`. Pre-seeded state can use
`REMOTE_CODEX_E2E_ROOT` with a dedicated directory under `.artifacts/test/desktop-e2e/`.

On macOS the suite starts a loopback-only OpenSSH daemon with temporary keys
and a host build of the execution service. It drops the SSH connection during
a file operation, retries in the editor, delivers a synthetic Tauri drop to
the native grant handler, and checks that the bytes reach the selected folder.
It also exercises a dirty editor handoff across native windows. Set
`REMOTE_CODEX_E2E_CODEX` to a compatible absolute Codex path to include the
conversation reconnect test. That case uses a local fixture provider and
checks that reconnecting an idle conversation sends no inference request.

The updater reads synthetic release metadata in RAW Test. The native suite
checks persistence, install rejection for the test binary and the restart
guards. The client update tests cover signature checks and atomic replacement
in temporary directories.

### Linux VM package tests

The `linux-service-vm` CI job runs the built x86-64 execution-service artifact
in Ubuntu 24.04 and AlmaLinux 9 userspaces on Linux VM runners. The native
macOS and Windows desktop jobs exercise platform WebViews and native windows.
The Linux package test uses the actual deployment script, verifies that a
stale write preserves the competing edit, and checks that an active transfer
blocks service replacement. After the transfer lock clears it verifies that
the new service keeps the installation identity and workspace data.

To repeat the Linux package test on a Mac with Docker Desktop running, build
the Linux execution service as above and use the local `desktop-linux` context.
Pre-pull either image if needed. The test starts a fresh offline container
inside the Linux VM with an unprivileged user, temporary state, and the binary
as its only read-only host mount. Apple Silicon uses x86-64 userspace emulation
for this local run. The Linux CI runner executes the x86-64 binary natively.

```sh
python3 tests/linux_service_vm.py --docker-context desktop-linux --image ubuntu:24.04 \
  target/x86_64-unknown-linux-musl/release/remote-codex-server
python3 tests/linux_service_vm.py --docker-context desktop-linux --image almalinux:9 \
  target/x86_64-unknown-linux-musl/release/remote-codex-server
```

### Native Codex and SSH integration

The native contract tests use `REMOTE_CODEX_TEST_BINARY` and temporary test state.
SSH acceptance requires an explicitly authorized disposable server:

```sh
cargo run --locked --target-dir .artifacts/test/rust -p remote-codex-test-support --bin acceptance -- --help
```

Provide the native Codex, packaged CLI, Linux service, SSH target, credentials and
report directory through the documented flags. Never use private conversations or
production workspaces as fixtures.

## Submitting changes

- Open pull requests against `dev`. The `Check summary` job passes when workflow
  lint, frontend, Rust, Linux deployment, macOS and Windows checks all pass.
- Each push to `dev` generates a `Release preview` in the Actions run summary.
  The manual `Release` workflow uses the same version and notes calculation for
  the selected commit, then builds, signs and publishes the packages.
- Discuss substantial changes in an issue first.
- Keep changes focused and reuse existing module boundaries.
- Describe the problem, resulting behavior and validation in the pull request.
- Include application and Codex versions, platform details and reproduction steps
  in bug reports. Remove credentials and private session content from logs.

Use [Issues](https://github.com/chanfeee/remote-agent-workbench/issues) and
[Pull requests](https://github.com/chanfeee/remote-agent-workbench/pulls) to contribute.
