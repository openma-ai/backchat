# Native UI verification record

Updated 2026-11-06. The acceptance target remains complete equivalence to the original application. This record does **not** establish that target has been met.

## Baseline and evidence levels

The original is Backchat 0.0.20, commit `0d2dcf6`, with its installed patched `@openma/common` 0.11.1. The original TypeScript application was rebuilt and launched. Its original smoke suite passed 36/36; that is a baseline result, not a native result. Tests of exported TypeScript functions are differential logic checks. Native tests dispatch real GPUI window mouse, key, paste and text events and capture the actual window. The locked macOS session required a test-gated event bridge; no desktop unlock was attempted.

All test roots are isolated under the task workspace. Original executable ACP fixtures produce deterministic protocol responses. Tests using them verify the native client, real subprocess lifecycle, file operations and persistence; they do not establish authenticated production-agent availability.

## Native interactions verified

| Area | Actual evidence | Scope |
|---|---|---|
| Input, replies, approval, cancellation | `evidence/native-chat-validation.json`; `evidence/native-chat-input.png`, `evidence/native-chat-permission.png`, `evidence/native-chat-config.png` | Chinese input, streamed reply, actual approved file write, Ask refusing edits, selected agent mode allowing a file write, rejected shell, stalled turn cancellation, queued Chinese/emoji prompt and draft persistence |
| Queue removal | `evidence/native-queue-removal-validation.json`, `evidence/native-queue-fixed-before.jsonl`, `evidence/native-queue-fixed-after.jsonl`, `evidence/native-queue-fixed-cancelled.jsonl` | Removed unsent prompt leaves no history row and does not cancel/finish the accepted active turn; Stop then cancels that turn |
| Errors and replay | `evidence/native-error-live.jsonl`, `evidence/native-error-reopened.jsonl`; `evidence/native-canonical-error.png` | Error footer resets busy state; closing/reopening preserves one user turn and its error |
| Goal controls | `evidence/native-goal-progress-v2.png`, `evidence/native-progress-resume-click.png` | Structured goal remains after a turn/restart; Resume starts the saved runtime and sends the control command; Chinese objective edit and advertised Clear work; control requests do not create synthetic user bubbles |
| Multi-agent pair | `evidence/native-pair-first-turn.json`, `evidence/native-pair-cancelled.json`, `evidence/native-pair-reopen-result.json`; `evidence/native-pair-reopened.png` | Two real ACP subprocesses, shared Chinese/emoji prompt, distinct member turn IDs, independent reply persistence, shared Stop cancels both. Actual app restart restores exactly two user turns/member and one reply copy, with no stuck running state. No new launcher added: original explicitly removed it. |
| Response selection | `evidence/native-response-annotation-wire.json`; `evidence/native-response-selection.png`, `evidence/native-response-annotation.png` | Actual mouse text selection, Add to prompt, Chinese comment, Cmd+Enter, annotation-only send; actual ACP wire and persisted annotation metadata match original formatting. Ask in side chat also verified through explicit send (`evidence/native-response-side-wire.json`, `evidence/native-response-side-sent.png`). |
| Search | `evidence/native-chat-search.png` | Saved Chinese prose found and conversation reopened; complete focus/archived-search matrix still pending |
| Project | `evidence/project-create-unicode.png`, `evidence/project-created.png` | Real create/settings/send/delegate and durable Unicode project; independent project runtime contract tests cover worker transport |
| Workspace | `evidence/workspace-create.png`, `evidence/workspace-first-turn.png`, `evidence/workspace-first-turn-receipt.json` | Real two-repository Git worktree creation and first prompt with actual cwd/additional directories; further existing-checkout tests tracked by their own receipts |
| Sidebar resizing and peek | `evidence/native-sidebar-drag.jsonl`, `evidence/native-sidebar-clamp.jsonl`, `evidence/native-sidebar-peek.jsonl`, `evidence/native-sidebar-close.jsonl`; `evidence/native-sidebar-peek.png` | Real mouse drag above, alongside and below the scroll area; source 200/560 CSS-pixel clamps; collapsed left-edge hover opens overlay, leaving closes it. Width restored to 240 after test. |
| Image attachments | `evidence/native-clipboard-image.jsonl`, `evidence/native-clipboard-viewer.jsonl`, `evidence/native-clipboard-focus.jsonl`, `evidence/native-image-viewer-focus.jsonl`; `evidence/native-image-attachments.png`, `evidence/native-image-viewer.png`, `evidence/native-clipboard-viewer.png` | Actual PNG clipboard Cmd-V, real capture file, 128×96 draft/sent thumbnails, two sent images in one row, image viewer without submitting, Escape restores exact originating thumbnail focus. Injected-steering image variant and all file formats are not covered by this receipt. |
| Settings sidebar | `evidence/native-settings-search-keyboard.jsonl`, `evidence/native-settings-focus-fixed.jsonl`; `evidence/native-settings-about.png` | Source Personal/Integrations/Archived groups, search filters visible localized labels, Tab/Shift-Tab focus, Enter changes page, Escape directly returns to app and Cmd-comma reopens correctly. Project rows implemented but their Settings-route GUI matrix remains pending. |
| Native UI tracing | `evidence/backend-final-telemetry.json` | Actual UI prompt and ACP completion share trace/parent relation; content-free UI span attributes and local diagnostics verified by independent native run. |
| Runtime location menu | `evidence/native-runtime-locations.png` | Actual Local footer opens account/local selector and preserves current image draft; authenticated remote choices are not verified by this capture. |
| Home, typography and chrome | `evidence/layout-token-baseline.json`, `evidence/sidebar-grid-baseline.json`, `evidence/original-markdown-fonts.json`, `evidence/native-tracking-metrics.jsonl`; original/native window captures | Source-derived geometry, all six semantic palettes, original native trafficlight calibration, variable font weight and letter spacing. Screenshots are scoped comparisons, not whole-application pixel equality |

Browser, MCP Apps, remote account/tasks, file/PDF preview, inline visualizations and side/native-child conversations have separate owned validation receipts. Their implementations are not marked verified here solely because they compile.

## Actual rich-text baseline

`evidence/original-markdown-baseline.json`, `evidence/original-rich-baseline.json` and `evidence/original-markdown-fonts.json` were captured from the running original renderer with Chromium DOM/CSS queries. The original has **no registered KaTeX or Mermaid plugin** at this entry point: mathematics remains literal Markdown text and Mermaid remains a plain fenced code block. Its chat code blocks have no code toolbar and no syntax highlighting. Native chat intentionally retains that behavior. The file preview is different: the original uses Shiki; native now uses the pinned original grammar/theme data through a Rust TextMate engine. See `FILE_SYNTAX_PARITY.md` for exact fixtures and the preserved original warm-V8 discrepancy; arbitrary grammar equality is not claimed.

Actual original chat fonts: `.SFNS-Regular` variable 430 for Latin, PingFangSC-Medium for regular Chinese, PingFangSC-Semibold for strong/headings, Menlo-Regular for fenced and inline code, PingFangSC-Regular for Chinese inside code, AppleColorEmoji for emoji. Computed CSS family strings alone were not considered sufficient evidence.

## Final history race regression

A readonly CLI session-status request can create a runtime `Chat` before the user opens that conversation. Native history loading now uses an explicit `history_loaded` marker instead of map-entry existence. Durable transcript events load first; already delivered canonical events merge by event ID, pending user turns retain order, and runtime readiness, configuration, queued prompts and permission requests survive hydration. Two regression tests exercise both an empty snapshot-created chat and an already-live chat with overlapping events. All 27 desktop tests passed after the repair (`evidence/hydration-full-desktop-tests.log`); the release-package GUI reproduction is verified separately by the final packaging owner.

## Remaining UI acceptance gaps

These are known gaps or unverified areas, not permission to reduce the requested scope:

- Full original E2E coverage is not reproduced on native GPUI; the case-by-case table distinguishes verified behavior, partial evidence and pending cases.
- Exact animated collapse/loading/shimmer transitions, history prepend anchoring and large-history virtualization are not fully equivalent. Native history currently loads and lays out more content than the original virtualized surface.
- Sidebar overflow boundary paint, hover-card behavior, workspace overflow actions and complete menu keyboard/focus-roving matrices remain incomplete or unverified. Edge resizing and collapsed peek have actual native receipts, but their animation/zoom/device matrices are not fully covered.
- Several composer selectors still use generalized native menu rows rather than all original grouped-search/height/keyboard details. The main Local footer now opens the target/location picker, but full live remote target coverage remains unverified.
- Rich Markdown HTML/footnotes/nested lists, per-run inline-code sizing/padding and live/settled parser fixtures now have focused source/native evidence (`MARKDOWN_SELECTION_PARITY.md`). Complete CSS auto-table sizing, HTML/protocol corners and whole-document Range whitespace remain open. File syntax has its separate pinned-Rust-engine evidence.
- Response keyboard selection, drag autoscroll, retained offscreen logical blocks and actual accessibility selection now pass focused native checks. Document-wide selection across never-rendered blocks, every global focus boundary and DOM Range whitespace in complex tables remain open.
- PNG clipboard and attachment Escape/focus semantics have actual native receipts. Mixed clipboard formats, native file-drop paint, global/side last-focused paste routing, image decode error fallbacks, accessibility, zoom/minimum-window-size and every theme require broader actual GUI coverage.
- Production-agent account tests are not passing: the real Claude adapter requested authentication and the real Codex prompt timed out. Deterministic ACP fixture success must not be described as successful production LLM execution.

The inventory is deliberately conservative: implementation, unit tests, source differential tests, actual GUI interactions and complete behavioral equivalence are separate claims.

## Subsequent focused parity receipts

These follow-ups do not close the full acceptance inventory: `QUEUE_UI_PARITY.md` records 11 native queue edit/reorder/steer stages with actual ACP wire checks; `FONT_TRACKING_PARITY.md` records 320 original/native font measurements and 12 mouse-origin keyboard-selection regressions; `EMOJI_FONT_PARITY.md` records exact pure-emoji advances and the complete 30+8,836 pre-wrap oracle; `BACKDROP_FILTER_PARITY.md` records 260 real GPU/Chromium blur profile samples, including half-opacity composition. Source docs contain the precise workspace evidence paths. Dialog lifecycle timing remains separate from the validated blur material.
