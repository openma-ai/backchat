# Runtime, workspaces, side sessions, and pair validation

This records evidence for the Rust migration, not a declaration of complete application equivalence. Paths below are relative to this `native` directory; no developer-specific home directory is required. Use the pinned Rust toolchain and dependencies described in README.md.

## Reproduce the executable contracts

```sh
cargo test --locked -p backchat-core --features test-fixtures \
  --test acp_contract --test background_process_contract \
  --test pair_contract --test shutdown_contract
cargo test --locked -p backchat-core --lib pair::
cargo test --locked -p backchat-core --test acp_codec_oracle \
  --test protocol_oracle --test native_agent_oracle \
  --test native_provider_oracle --test fork_point_oracle
cargo test --locked -p backchat-core --features test-fixtures \
  --test runner_contract --test installer_contract --test project_workspace
cargo test --locked -p backchat-core --lib workspace_service::
```

These commands create isolated temporary directories and use the real Rust fixture executable through child-process stdin/stdout. They do not read provider credentials or claim authenticated model execution. Network-facing contracts use local loopback services unless explicitly marked as a live adapter smoke test. The ignored ACP test requires the original source fixture and remains explicitly ignored in the normal run.

The final process regression on 2026-11-06 07:17 UTC passed **25 tests**: 15 ACP, 3 background process, 4 pair, and 3 shutdown, with one existing ACP test ignored. Desktop `cargo check` also passed after the cleanup change. Original-produced differential fixtures include 710 ACP codec cases, 178 managed/OpenAI Agents/Cursor protocol cases, 81 native-agent cases, 429 supplemental provider cases, and 16 fork-point/avatar cases. Pair unit tests compare 20 transport envelopes and 66 capability/version cases. Test case totals are not equivalent to UI feature coverage.

## Source behavior used as the reference

The reference is the original Backchat source and its installed, patched `@openma/common` 0.11.1, not an unapproved upgrade to 0.13.1. Relevant originals include `../src/main/session-manager.ts`, `../src/main/pair-manager.ts`, `../src/main/workspace-service.ts`, `../src/main/worktree-manager.ts`, `../src/renderer/src/components/shell/SideChatPanel.tsx`, and `../src/renderer/src/components/chat/PairChatView.tsx`. Capture scripts in `scripts/` and expected outputs in `crates/backchat-core/tests/fixtures/` allow inspection of the comparison inputs.

- ACP initialization and negotiated capabilities, session new/load/fork, prompt/cancel/config/modes/auth, permission response, callback request/response/error evidence, terminal operations, FIFO queues, queued edits, steering, and shared-window snapshots are exercised through real child processes.
- Shared Runtime persistence has one process owner. Window listeners independently subscribe; repeated identical chunks remain distinct events, and additional windows do not duplicate durable writes. Queued user display metadata becomes durable only when its prompt actually starts.
- Pair IPC fan-out shares a turn identifier. The original GUI PairChatView instead sends an independent turn per member with a shared UI busy state. Both paths retain this distinction. Tests cover ordered readiness, one failed child without tearing down its sibling, cancel, disposal, restart hydration, release, metadata, and managed per-member workspaces.
- **Original releaseMember SQL behavior is intentionally preserved:** PairManager passes empty agent_id/cwd and null pair_id to upsertSession; the original SQL overwrites agent_id/cwd but its COALESCE keeps pair_id. Runtime ownership is released while this persisted association remains. `pair-release-oracle.json` was captured from the original manager and actual original SQLite store. This is an existing baseline inconsistency, not evidence that release clears the database association.
- Managed workspaces create owned worktrees without changing source checkout branches. Linked workspaces adopt existing checkouts; delete preserves those directories. Live/external deletion is rejected. Ten real temporary-Git tests cover branch/base validation, dirty preflight, multi-repository rollback, branch cleanup, mapping, and legacy manifests.

## Native interaction evidence

The accompanying migration workspace contains sanitized receipts and screenshots in `validation/`. These came from actual GPUI mouse/key dispatch and the native executable, using explicitly isolated fixture data:

- `workspace-first-turn-receipt.json`: create a Chinese-named two-repository workspace, select it, and complete a prompt with primary cwd and additional directories.
- `workspace-existing-receipt.json`: select an existing branch checkout, align the second repository, and persist a linked workspace without creating extra worktrees.
- `side-independent-fork.json`, `side-native-expanded.png`, `side-native-final.png`, `side-terminal.png`: selected-message fork, expanded native child process text, trailing child answer, and a genuine PTY command.
- `native-response-side-created.png` and `native-response-side-sent.png`: selected response becomes a side composer annotation without auto-send, followed by an explicit user send and actual ACP response.
- `native-pair-reopened.png`: independent member replies and persisted pair reopening, following the original removed standalone pair-creation entry point.
- `browser-crash-receipt.json`: genuine CEF renderer crash, source-format durable diagnostics, surviving helper, and same-tab reload restoring the DOM.
- `browser-data-latest-receipt.json`: actual HTTP cookies and local storage cleared; a real download completed in the configured directory with matching contents.

## Shutdown guarantees and boundaries

Each owned ACP or terminal child runs in its own process group. A synchronous group owner now survives in its waiter; cancellation or Tokio runtime destruction kills the owned group even if asynchronous graceful-stop escalation cannot run. Normal terminal stop first sends SIGTERM and permits its existing timeout. Interactive PTY cleanup kills the foreground job group and owned shell group. Completion clears ownership to avoid later PID reuse. The shared Runtime then signals its completion barrier and flushes canonical persistence; the application separately closes its control endpoint and flushes telemetry/diagnostics.

The new shutdown contracts record actual parent and descendant PIDs, confirm a terminal tree survives SIGTERM, then assert both PIDs and the process group disappear. An unrelated sentinel process is checked alive afterward. The PTY contract separately checks shell/descendant cleanup. This does not prove cleanup of intentionally daemonized processes that detach into an unrelated session, or every shell job-control arrangement.

Remaining known boundaries:

- macOS Dock/system Quit bypasses the app's local-task confirmation because the pinned GPUI platform has no applicationShouldTerminate callback. Explicit app Quit goes through the native confirmation; shutdown cleanup still runs on application termination. No risky unverified vendor lifecycle patch was introduced at the freeze.
- Control close stops accepting new work asynchronously; outstanding NDJSON connections may keep the socket until process exit. Startup verifies ownership and removes a stale socket.
- Real authenticated provider streaming/child-agent execution and real OpenMA account/runner deployment were not established by local executable fixtures. Installed original Claude/Codex adapters initialized; authenticated prompt results are recorded separately as unsuccessful/incomplete, not passed.
- CEF crash/reload is verified. A deliberate JavaScript hang did not trigger the unresponsive callback in the locked desktop environment, so that callback is implemented but not actually exercised. Native Save Panel interaction for ask-before-download is also unverified.
- Recent/artifact empty-rail suggestions, final project identity details, and focused side image-paste routing compile but have not all received fresh post-freeze screenshot validation. Exact legacy glyph rendering, all cross-window layout/keyboard edges, and every provider-specific nested permission UI remain outside the evidence above.
- Original browser credential listing/import are already placeholders. Their limitations are preserved rather than represented as newly implemented password migration.

## Nested release-browser regression — 2026-11-06 07:46 UTC

The first final-package launch exposed a packaging-only failure: standalone helper tests passed, but the helper nested under the desktop application exited with SIGTRAP during `cef_initialize`. The official pinned `cef_types.h` specifies that empty `framework_dir_path` and `main_bundle_path` resolve against the **top-level** application bundle. The Chromium framework is inside the nested BackchatBrowser bundle, not the outer desktop bundle.

The helper now supplies explicit canonical paths for its own framework and bundle. This retains Chromium sandboxing and requires no environment override. The unchanged failing executable first succeeded using the equivalent official command-line switches, establishing the cause. A newly built release helper then passed actual DOM rendering, deliberate renderer crash, durable diagnostics and same-tab reload in a separate nested application layout, with no path switches supplied. Receipt: `validation/nested-browser-release-receipt.json`; build and smoke logs: `migration/nested-browser-release-build.log` and `migration/nested-browser-smoke.log`. Final desktop-package mouse/keyboard evidence must come from its own application instance; an older test application's MCP endpoint is not acceptable substitute evidence.
