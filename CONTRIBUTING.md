# Contributing to RAW

For release downloads and usage, see the [README](README.md#installation).
This guide covers building and testing the source checkout.

## Build from source

Local CLI and desktop builds target macOS on Apple Silicon and Windows 11 x64. Both embed a Linux
x86_64 execution service, which must be built first.

### Dependencies

- Git and Xcode Command Line Tools.
- Rust through rustup; `rust-toolchain.toml` selects the project toolchain.
- Zig 0.14.1 and cargo-zigbuild 0.23.4 for cross-compiling the Linux service.
- Node.js 24 and npm for the desktop application only.

Install Zig using the [official downloads](https://ziglang.org/download/), and make
`zig` available on PATH. Clone the repository:

```sh
git clone https://github.com/touale/remote-codex.git
cd remote-codex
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

## Development

Start the desktop development application after preparing the service:

```sh
npm --prefix apps/desktop run tauri -- dev
```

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

## Validation

Run checks appropriate to the change. Add focused tests for observable behavior;
avoid tests that merely repeat implementation details.

### Rust

```sh
cargo fmt --all --check
cargo clippy --workspace --exclude remote-codex-desktop --all-targets --locked -- -D warnings
cargo test --workspace --exclude remote-codex-desktop --all-targets --locked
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
cargo run --locked -p remote-codex-test-support --bin acceptance -- --help
```

Provide the native Codex, packaged CLI, Linux service, SSH target, credentials and
report directory through the documented flags. Never use private conversations or
production workspaces as fixtures.

## Submitting changes

- Discuss substantial changes in an issue first.
- Keep changes focused and reuse existing module boundaries.
- Describe the problem, resulting behavior and validation in the pull request.
- Include application and Codex versions, platform details and reproduction steps
  in bug reports. Remove credentials and private session content from logs.

Use [Issues](https://github.com/touale/remote-codex/issues) and
[Pull requests](https://github.com/touale/remote-codex/pulls) to contribute.

### Windows builds

Install Rust MSVC, Visual Studio Build Tools with Desktop development with C++, and Node.js 24.
Build the Linux execution service on Linux/WSL using the commands above, or supply an existing build:

```powershell
$env:REMOTE_CODEX_SERVER_ARTIFACT = 'C:\build\remote-codex-server'
cargo build --release --locked -p remote-codex
npm ci --prefix apps/desktop
npm --prefix apps/desktop run tauri -- build --bundles nsis
```

The CLI is `target/release/remote-codex.exe`; the per-user installer is in `target/release/bundle/nsis`.
Windows CI checks native compilation and isolated UI fixtures. Windows 11 device acceptance remains required for terminal interaction, credential storage, SSH recovery, and installer updates.
