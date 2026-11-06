# Rust / GPUI delivery status — 2026-11-06

**The requested complete UI/UX and business equivalence has not been achieved.** This is a working native migration with actual integration evidence and explicit outstanding obligations. The requested scope has not been reduced to an MVP. A launchable application is not evidence of complete acceptance.

## Baseline and implementation

- Original Backchat snapshot: `0d2dcf6`, package 0.0.20. Source outside `native/` is unchanged. Local branch: `rewrite/rust-gpui`.
- Original shared dependency: patched `@openma/common@0.11.1`, not the separately inspected 0.13.1. Related shared protocol/configuration/event/business behavior is implemented in Rust inside `backchat-core`. Original common sources and other consumers were not modified.
- App UI is native GPUI 0.2.2 with documented vendored patches. Application/runtime/shared services are Rust. CEF is a separate sandboxed process for browser pages and HTML MCP Apps; necessary browser-side JavaScript and original resources remain.
- Rust 1.99.1, committed Cargo.lock, CEF Rust 148.4.0 and CEF archive 148.0.10 are the recorded build inputs. Chromium 148.0.7778.218 differs from original Electron Chromium 148.0.7778.280.
- No main-branch push, merge, release publication or user-data overwrite was performed. Tests use isolated data roots.

## Build and run

Follow [README](../README.md) for release build and self-contained macOS packaging. The task delivery directory contains `Backchat Rust.app`, with desktop, browser/framework/helpers and CLI inside the bundle. `Contents/Resources/build-manifest.json` records the source commit, release-input SHA-256 values and bundle paths. The CLI is `Contents/MacOS/bin/backchat`; it is deliberately separate from `Contents/MacOS/Backchat` because the target filesystem is case insensitive. It is ad-hoc signed, not Developer ID signed or notarized.

Normal launch uses the original `~/.oma` root. An isolated test run requires **both** `BACKCHAT_TEST_HOOKS=1` and `BACKCHAT_HOME=/absolute/test/root`; `BACKCHAT_HOME` alone is ignored. Neither is enabled in the shipped Info.plist. Agent adapters retain their original installation and authentication requirements.

## Final source validation

The final full core suite passed **152 tests**, **0 failed and 0 ignored**, across 48 test binaries. The desktop suite passed **27 tests**, **0 failed and 0 ignored**. The core run explicitly included the otherwise ignored original-Node-fixture and CEF cases. Many tests execute hundreds of original differential cases; these counts are not counts of completely equivalent UI features.

Tests exercise real SQLite, Git/worktrees, HTTP/SSE/WebSocket and Unix sockets, ACP child processes, PTYs, process groups and Chromium. Shutdown tests check actual TERM-resistant child/descendant PID and process-group disappearance while unrelated sentinel processes survive, then verify durable conversation persistence.

Actual GPUI input-event checks cover Chinese/emoji input, fixture streaming and persistence, permission acceptance/rejection and real file writes, queued prompt removal, cancellation, replay deduplication, goal controls, dual-agent send/cancel/reopen, text selection and side-chat annotations, clipboard images/viewers, sidebar resizing/clamps/peek, traffic-light geometry, settings search/keyboard navigation, browser dialogs/find/zoom/annotations, MCP Apps, inline visualizations, local file/Git/PDF views and managed/linked workspaces. Exact scope is in [UI validation](UI_VALIDATION.md), [runtime validation](../RUNTIME_VALIDATION.md) and [backend evidence](../BACKEND_PARITY.md).

The final release check also exposed a session initialization race: a CLI status query could create an empty UI chat entry before its persisted history was loaded. The fix tracks history hydration separately, merges live canonical events by identity, and preserves queue/runtime state. Two additional regression tests cover status-before-open and live-event/queued-turn merging.

The packaged app is tested separately; its artifact receipt lives alongside the delivery and is not inferred from source tests. Logs and additional execution receipts remain in the task workspace's `migration/` and `validation/`; portable selected evidence is in `docs/evidence/`.

## Outstanding acceptance requirements

- Full original E2E coverage and pixel/interaction equality are not established. [Original case table](UI_TEST_CASES.md) retains Pending/Partial cases. All themes, accessibility, focus/menu matrices and platform/window combinations need broader verification.
- History virtualization, prepend anchoring, streaming pacing and some animation/loading transitions remain different or incomplete. Several settings/composer/menu surfaces still need exact original detail matching.
- Markdown HTML/footnote/nested-list/table/inline-code edges, keyboard selection and drag autoscroll remain incomplete. File syntax uses Syntect with original palette assets, not identical Shiki grammar behavior.
- Remote OpenMA account/task/runner contracts pass local tests, but production authenticated flows and remote queue edit/reorder/clear UI are not fully verified or equivalent. Real Claude requested sign-in; a real Codex prompt timed out after initialize/session creation. Fixtures are not claimed as authenticated LLM completions.
- App update identity, checks, errors and unsigned/dev guards pass 518 original differential cases plus real HTTP tests. Signed update downloading/installing/restart handoff is not migrated.
- Detached browser DevTools opens, but device emulation toolbar behavior was not reproduced. CEF crash/reload, data clear and download-path tests passed. The renderer-unresponsive callback was not observed in a locked-Mac hang test. Complete print/save/native-dialog/platform behavior remains unverified.
- Explicit app Quit has original confirmation and a cleanup barrier. Dock/system Quit can bypass confirmation through GPUI's platform lifecycle; cleanup still runs. This remains a behavior gap.
- Native startup/action telemetry, OTLP JSON/protobuf, span relationships, filtering and diagnostics are tested. Chromium LongAnimationFrame sampling has no equivalent native instrumentation yet.
- Pair member release preserves the original SQL COALESCE behavior that can retain pair_id while blanking agent/cwd. This original defect is documented rather than silently changed during the equivalence migration.

The [259-entry matrix](../BACKEND_CHANNEL_STATUS.md) reports 240 integrated, 5 partial, 13 native test counterparts and 1 native direct entry. Integrated means a real consumer calls the service; it does **not** mean every behavior is equivalent. No completion percentage is claimed.

The original baseline itself was not all green: initial unit run 2,581 passed/31 failed; missing Chromium installation resolved three environment failures, and the targeted failed-subset rerun was 302 passed/28 failed. Original smoke passed 36/36. These original results are distinct from native results.
