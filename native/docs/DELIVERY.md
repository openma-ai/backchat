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

## Checkpoint source validation (`d4c50f0`)

At that checkpoint, the full core suite passed **152 tests**, **0 failed and 0 ignored**, across 48 test binaries. The desktop suite passed **27 tests**, **0 failed and 0 ignored**. The core run explicitly included the otherwise ignored original-Node-fixture and CEF cases. Many tests execute hundreds of original differential cases; these counts are not counts of completely equivalent UI features.

Tests exercise real SQLite, Git/worktrees, HTTP/SSE/WebSocket and Unix sockets, ACP child processes, PTYs, process groups and Chromium. Shutdown tests check actual TERM-resistant child/descendant PID and process-group disappearance while unrelated sentinel processes survive, then verify durable conversation persistence.

Actual GPUI input-event checks cover Chinese/emoji input, fixture streaming and persistence, permission acceptance/rejection and real file writes, queued prompt removal, cancellation, replay deduplication, goal controls, dual-agent send/cancel/reopen, text selection and side-chat annotations, clipboard images/viewers, sidebar resizing/clamps/peek, traffic-light geometry, settings search/keyboard navigation, browser dialogs/find/zoom/annotations, MCP Apps, inline visualizations, local file/Git/PDF views and managed/linked workspaces. Exact scope is in [UI validation](UI_VALIDATION.md), [runtime validation](../RUNTIME_VALIDATION.md) and [backend evidence](../BACKEND_PARITY.md).

That checkpoint release check also exposed a session initialization race: a CLI status query could create an empty UI chat entry before its persisted history was loaded. The fix tracks history hydration separately, merges live canonical events by identity, and preserves queue/runtime state. Two additional regression tests cover status-before-open and live-event/queued-turn merging.

The packaged app is tested separately; its artifact receipt lives alongside the delivery and is not inferred from source tests. Logs and additional execution receipts remain in the task workspace's `migration/` and `validation/`; portable selected evidence is in `docs/evidence/`.

## Continuation after the checkpoint

The original 2026-11-06 08:10 UTC delivery deadline was missed. The existing app/ZIP are unchanged; continuation source and test evidence do not retroactively change the checkpoint artifact or its acceptance status. All source changes remain on `rewrite/rust-gpui`, without a push or merge.

| Area | New implementation and actual evidence | Remaining acceptance work |
|---|---|---|
| Long history | Offscreen layout skipping, original1600-event pages,1600→2424 prepend with exact Unicode paragraph preservation, independent pair/side/inherited history, route revisit memory, follow/settle behavior. Optimized native Cmd+K search paged to an old tall turn, centered at346.5px and expired its highlight. See [history](HISTORY.md). | Full original conversation/window/theme case inventory. |
| Streaming and disclosure | Native paced streaming,3314 original parser snapshots and2234 Chromium DOM prefixes; original thought timing across125 event sequences; real process/plan/tool height/opacity, anchor preservation, hidden/inert thought/group bodies and retained nested state. Continuous native Metal glyph shimmer, rotating chevrons/spinners and source pulse timings. | Original process-section/steering/group waiting projection has2,943 differential cases and actual7/8-stage original/native evidence; remaining animation/window case inventory is still open. |
| Markdown and selection | GFM/HTML/footnotes/nested lists/tables, mixed native fonts and inline boxes, settled thought typography, offscreen selection, keyboard boundaries, drag autoscroll, link menus and same-frame clicks have dedicated source/native evidence. See [Markdown](MARKDOWN_SELECTION_PARITY.md). | Pinned Rust TextMate/Shiki language/theme and actual file-preview evidence is in [file syntax](FILE_SYNTAX_PARITY.md); broader complete-case coverage remains pending. |
| Composer/authentication | Source-derived menu search/hierarchy/model authority; canonical auth evidence, same-ID reconnect, credential isolation, live logout/manual model retry, shared measured Settings/composer modal and original Tab trap. Fourteen native recovery behaviors plus measured geometry and a real14-second pending ACP inspection. See [authentication](AUTHENTICATION.md) and [menus](COMPOSER_MENUS.md). | Auth backdrop's4px blur and other unmeasured settings/menu details; production provider authentication. |
| Keyboard and sidebar | Actual50 Tab/Shift+Tab destinations match the original fixture; section primary/action targets now match original bounds, focus rings follow keyboard/pointer modality, native Settings shortcut/Escape returns correctly. Original traffic-light reservation retained. | Recorded Settings22-forward/12-backward traversal, filter/Enter, full Enter/Space link semantics and wide/narrow heatmap scrolling now pass. Remaining route/popup/Settings matrices are open. |
| Remote queue | Native edit/reorder/remove controls and clear service validated with original/local server contracts and native input. | Production authenticated remote account/task flows; fixtures do not establish account access. |
| Updates and lifecycle | Real isolated Mach-O update install, SHA512/integrity checks, rollback/relaunch; Dock/system Quit confirmation, Cancel/owned-process cleanup and retained background runner. See [updates](UPDATES.md) and [platform](../PLATFORM_PARITY_VALIDATION.md). | Real signed production release/update validation and remaining complete platform matrix. |
| Embedded browser | Real device toolbar and screencast input/rotation, Chinese/emoji IME, renderer unresponsive→responsive with diagnostics, print dialog open/Cancel, actual credentialed favicon fetch/native paint/title normalization. | Save native dialog confirmation/cancellation remains unverified under the locked Mac; remaining browser cases are tracked explicitly. |
| Native diagnostics | Source threshold/field oracle and actual slow GPUI render/input spans, no idle accounting; export-disabled still records local diagnostics. | Native active CPU work is measured, not Chromium script attribution or GPU completion. |

The optimized continuation desktop was built and used for the history-search check; later UI edits have separate debug builds and focused native checks. A newly packaged continuation application has not yet replaced or superseded the preserved checkpoint.

## Outstanding acceptance requirements

Full original E2E coverage and pixel/interaction equality are not established. [Original case table](UI_TEST_CASES.md) retains Pending/Partial cases. Every original UI/UX and business behavior remains required; successful fixtures or a launchable package do not reduce that scope. [The active work list](PARITY_TODO.md) separates verified pieces from remaining work.

Production OpenMA account/task/runner validation still requires the owner's intended sign-in flow. Real Claude requested sign-in; a real Codex prompt timed out after initialize/session creation. No fixture completion is presented as an authenticated LLM completion. An earlier secure owner login request has not yielded confirmed successful authentication, and no real user data is modified to bypass it.

Pair member release preserves the original SQL COALESCE behavior that can retain pair_id while blanking agent/cwd. This original defect is documented rather than silently changed during the equivalence migration.

The [259-entry matrix](../BACKEND_CHANNEL_STATUS.md) reports 240 integrated, 5 partial, 13 native test counterparts and 1 native direct entry. Integrated means a real consumer calls the service; it does **not** mean every behavior is equivalent. No completion percentage is claimed.

The original baseline itself was not all green: initial unit run 2,581 passed/31 failed; missing Chromium installation resolved three environment failures, and the targeted failed-subset rerun was 302 passed/28 failed. Original smoke passed 36/36. These original results are distinct from native results.
