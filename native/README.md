# Backchat — Rust / GPUI migration

This directory contains the native implementation beside the preserved TypeScript application. It is an ongoing parity migration, not a claim that every original feature has passed equivalence verification. The original application at source snapshot `0d2dcf6` and its patched `@openma/common@0.11.1` dependency are the behavior baseline. Updating to common 0.13.1 would change that baseline and is not part of the migration.

## Components

- `backchat-desktop`: GPUI-rendered application windows, native text editing and macOS window controls. GPUI 0.2.2 is vendored with documented CoreText and test-harness patches.
- `backchat-core`: SQLite/TOML persistence, ACP process/runtime ownership, agent installation, queues, scheduling, projects and workspaces, account/runner/direct-agent clients, PTY terminal, browser/MCP services.
- `backchat-browser`: sandboxed CEF subprocesses. Browser pages and MCP HTML applications require a web engine; the host, transport and application UI are Rust. The existing page-script snippets run inside Chromium as platform integration code.

## Build on Apple Silicon macOS

Install Rust **1.99.1**, Apple Command Line Tools, CMake and Ninja. Set `CEF_PATH` to the directory exported by the official `export-cef-dir` utility for **CEF 148.0.10**. The exact expected archive is:

```
cef_binary_148.0.10+g7ee53f5+chromium-148.0.7778.218_macosarm64_minimal.tar.bz2
SHA-1: f071b9ce7629434c5315d283e8ff1834503fc740
```

The CEF Rust crate is pinned to `148.4.0`; all transitive dependencies are in `Cargo.lock`. CEF uses Chromium **148.0.7778.218**. The original Electron 42.11.16 uses Chromium **148.0.7778.280**. This patch-level engine difference remains a compatibility limitation; it is not hidden by the UI.

From this directory:

```sh
export CEF_PATH=/absolute/path/to/cef148
export SDKROOT="$(xcrun --sdk macosx --show-sdk-path)"
export LIBCLANG_PATH=/Library/Developer/CommandLineTools/usr/lib
cargo build --locked --release -p backchat-desktop -p backchat-browser -p backchat-core
python3 scripts/package-macos.py \
  --desktop target/release/backchat-desktop \
  --browser target/release/backchat-browser \
  --cli target/release/backchat \
  --cef "$CEF_PATH" \
  --output dist/Backchat.app
open dist/Backchat.app
```

If `CARGO_TARGET_DIR` is set, use its `release/` executables in the packaging command. Packaging copies Chromium and all helper executables inside the application and verifies its ad-hoc signature. The result does not need this repository or a Node runtime to open. Agent adapters have their own installation/runtime requirements, as in the original application. The app is not notarized or published by this task. Packaging refuses to overwrite an existing app.

## Data and validation

Normal execution uses the original `~/.oma` data root. Existing SQLite schemas, TOML configuration, session IDs and wire protocols are preserved or migrated additively. Do not run the original and native apps concurrently against one data directory until concurrent ownership has been verified for your workflow. Take a backup before using an unvalidated migration against important data.

Automated validation uses a separate root. Both environment variables are required to opt into the input-event harness; the delivered bundle has neither set:

```sh
BACKCHAT_TEST_HOOKS=1 BACKCHAT_HOME=/absolute/isolated/directory \
  dist/Backchat.app/Contents/MacOS/Backchat
```

With those explicit test settings, the browser also uses Chromium's mock keychain, allowing tests on a locked Mac without touching the user's keychain. Production execution uses the normal macOS keychain. `BACKCHAT_BROWSER_EXECUTABLE` is accepted only in test mode. The event harness dispatches actual GPUI input events; it is not a substitute implementation of application actions.

```sh
cargo test --locked -p backchat-core --features test-fixtures
cargo test --locked -p backchat-desktop
```

`fixtures/` contains outputs captured by running the original TypeScript implementations. `scripts/*oracle*` and `scripts/capture-*` regenerate those baselines using the original repository's locked Node dependencies. Native tests compare Rust outputs with those files and exercise real SQLite, HTTP/SSE/WebSocket, ACP child processes, PTYs and Chromium as applicable. Test-only ACP fixture executables are gated behind the `test-fixtures` feature and are not in the packaged app.

Real account validation is distinct from fixture validation: during migration the Claude adapter required sign-in and a Codex prompt timed out after initialization/session creation. Those attempts did not prove a live authenticated completion.

See [delivery status](docs/DELIVERY.md), [UI validation](docs/UI_VALIDATION.md), [channel matrix](BACKEND_CHANNEL_STATUS.md), [backend evidence](BACKEND_PARITY.md), [runtime evidence](RUNTIME_VALIDATION.md), and [CLI usage](CONTROL.md). Portable UI evidence is included in `docs/evidence/`; the task workspace's `migration/` and `validation/` directories retain full execution logs and additional receipts. Passing tests does not establish full original UI/UX equivalence.
