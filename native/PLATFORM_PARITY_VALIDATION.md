# Native platform follow-up validation

These checks were run on macOS arm64 on 2026-11-06 against source builds after the delivered checkpoint. They do **not** update or certify the checkpoint `.app`/`.zip`, and do not establish full application equivalence. All fixtures use separate task-owned roots and app bundle identifiers.

## Pinned implementations and baseline

- GPUI 0.2.2, vendored native macOS platform implementation.
- CEF Rust 148.4.0+148.0.10; Chromium 148.0.7778.218. Actual bundled DevTools `DeviceModeModel`, `DeviceModeView`, `InspectedPagePlaceholder`, `ScreenCaptureModel`, and `ScreencastView` were inspected before the embedding adapter was written.
- Original browser command: `src/main/browser-data-broker.ts`, `openDeviceToolbar`: detached DevTools, 160 ms delay, Shift+Cmd+M. The Rust implementation uses the same native Chromium device controls and toggle; it does not invent a separate preset catalogue.
- Official Chromium `DevToolsWindow::DecorateFrontendURL` supports `--devtools-flags=can_dock=true`; the real frontend gates emulation UI on `can_dock` even in a detached CEF window. Reference source is pinned under the task's `dependency-cache/cef148-official/`.
- Official CDP Emulation and Input APIs supply device metrics, touch, key dispatch, editable composition, text commit and screencast transport. Page application logic remains in Chromium; the Rust-owned frontend adapter only replaces the embedding services Electron normally supplies.

## OS quit and native prompts

Original main-process behavior requires confirmation before stopping local agents or a hosted runner. macOS `applicationShouldTerminate:` now requests that same confirmation; approved explicit `App::quit()` marks the subsequent native termination as approved, so it does not re-prompt. Closing the last window does not dispose process-owned sessions.

Actual receipts in the task workspace:

- `validation/os-quit-home/quit-bridge-receipt.json`: OS terminate request, repeated request leaves one prompt, native Cancel keeps the ACP process alive, native confirmation exits both application and agent.
- `validation/os-quit-modal-home/keyboard-receipt.json`: Return selects the original cancel default; Escape cancels; closing the only window keeps ACP alive; windowless Escape cancels and the windowless Stop button exits.
- `validation/update-native-handoff-receipt.json`: updater's `PromptButton::ok` is the Return default at index 1; Escape and Later preserve ready state; confirmed update cleans up the old fixture process and relaunches only the fixture app.

Inputs were either external CGEvent Escape or a doubly gated Cocoa NSEvent test bridge. The bridge reads actual window/button geometry and posts ordinary mouse/key events. It never invokes a prompt answer, button action, or quit callback directly. These are native-control tests, not claims of physical mouse/keyboard interaction while the Mac is locked.

## Process-owned OpenMA services

`openma_services.rs` retains account, task, runner, project services and their Tokio executor per storage root. Each window has a unique owner and its own event subscription. Window Drop releases that owner/subscription only; application shutdown stops the process services once.

The `windows_share_services_and_executor_survives_client_drop` test verifies pointer identity, one-time runner restore, dropping all client references/reopening, actual asynchronous work after that drop, and idempotent stop. Log: `migration/openma-services-test.log`.

A live loopback-cloud two-window event-delivery test is still not recorded here. The existing remote queue fixture contains durable snapshots and an unavailable endpoint; it cannot prove fresh transport delivery.

## Device toolbar and live preview

Verified source-built behavior:

- Actual Responsive controls, native preset menu selection of iPhone 12 Pro, rotation, DPR menu, device/touch type controls, and disabling emulation. The inspected DOM reports 390×844 / 844×390, DPR 3, touch enabled and the iPhone UA; Desktop returns touch 0 and DPR 1.
- `setInspectedPageBounds` is forwarded from the trusted DevTools client to the CEF OSR view. Width/height-zero optimization is expanded to the real emulated content dimensions. Neither website console messages nor page script can invoke that resize channel.
- The detached toolbox contains live inspected-page pixels through Chromium's real ScreencastView. Its existing mouse, wheel and overlay input model is retained; standalone screencast frame padding is removed because DeviceModeView already owns the device frame.
- A native editable proxy supplies IME composition and text commits to the inspected target. Full Unicode is retained, including surrogate pairs; standard macOS editing commands are forwarded through CDP's native editor-command field.
- Main GPUI pane uses an aspect-preserving contained rectangle during emulation. Mouse/wheel coordinates, native IME rectangle, and annotation coordinate transforms use the corresponding physical/CSS coordinate spaces. Ordinary non-emulated geometry is unchanged.
- Native DevTools close resets the physical viewport. Lifetime tracking uses stable CEF browser identity, not a frame URL that may already be gone during destruction. Reopened frontend readiness waits for the inspected target. Hidden/disabled preview cancels delayed capture and does not retain a running screencast.

Actual evidence:

- `validation/device-live-verified-home/device-controls-receipt.json`: source helper preset + rotation; `preview-input-receipt.json`: real preview canvas click and Chinese/emoji key input.
- `validation/device-toolbar-verified-home/device-options-receipt.json` and `device-responsive-receipt.json`: actual native More menu, DPR/device-type controls, width/height edits and Desktop mode.
- `validation/device-surface-home/scaled-pointer-receipt.json`: actual GPUI menu → toolbar; 844×390 page contained in 379×175.13; real scaled GPUI mouse/text/click causes DOM input and button output `Scaled native 中文🙂`.
- `validation/device-surface-home/source-ime-receipt.json`: source build, no adapter injection; real composition `拼音`, committed `中文🙂`, Cmd+A replacement `IME ready🙂`, real preview wheel scrollY=300.
- `validation/device-surface-home/reset-metrics.json`: native macOS close button restores 379×742 / DPR 1 / touch 0.
- `validation/device-surface-home/reopen-receipt.json`: source frontend reinitializes after native close/reopen. `disabled-lifecycle-receipt.json`: initialized true, enabled false, casting false, mounted false.
- `validation/device-surface-home/annotation-after-close-receipt.json`: original normal-page picker commits `html > body > h1` and creates a real screenshot attachment. While DevTools is open, annotation is rejected exactly as `browser-element-picker.ts` requires; that guard was not relaxed.
- Screenshots: `device-live-verified-home/live-preview.png`, `device-surface-home/scaled-input.png`, `device-surface-home/annotation-normal.png`, and `device-surface-home/source-ime-preview.png`.
- `migration/device-surface-tests.log`: 2 native viewport geometry tests pass. `migration/device-integrated-build.log` and `migration/device-lifecycle-final-build.log`: successful source builds.

Not established by these receipts: physical OS IME candidate-window positioning in the detached toolbox, clipboard contents from a real user clipboard, all device-specific hardware features, or accessibility equivalence of the emulated web content. These require separate verification and are not represented as complete.

## Test isolation

The native bridge requires both `BACKCHAT_TEST_HOOKS=1` and an explicit `BACKCHAT_HOME`. Browser test overrides are similarly gated. Helpers use Chromium's documented mock keychain in these test runs; no user Keychain credentials are read. Only task-owned probe applications, loopback fixtures, and roots were launched or stopped. Delivered artifacts were preserved.

## Authentication recovery and session restart

The native actor now owns same-conversation process replacement. `RuntimeSender::restart_session(StartSession, SessionOptions, RestartMode)` returns a correlated receiver; success is the original `{session_id,status:"restarted"}` only after the replacement completes initialization and session setup. `AfterTurn` returns `{status:"pending"}` while a turn/steering operation is active, then replaces the child at its real prompt boundary. `Now` follows the original immediate-interruption behavior. This distinction was checked directly against `common-source/published/dist/session-orchestrator/index.js:128` and `src/main/session-manager.ts:569,2592`; it is not inferred from the UI label.

A live restart retains the authoritative ACP identity, cwd, additional directories and request metadata, refreshes the executable/environment and MCP descriptors, disposes old process/terminal/permission work, and transfers queued prompts exactly once. It does not automatically replay a failed prompt. Failed replacement settles carried queued work and never reports success. Process ownership uses counted RAII leases so a closing actor cannot erase a newly started actor with the same local ID, including task-abort shutdown.

The original renderer `#modelAuthRecovery` permits a manual retry after a confirmed model change. The native established-session auth state now matches that gate: same model remains blocked; a genuinely different confirmed model clears the block; a failed initial setup cannot be cleared by a selector response. Blocked submissions are rejected rather than left queued for a future silent replay.

The official ACP v1 session setup, authentication and session-config pages were re-read on 2026-11-06. Loading remains capability-negotiated; `authenticate` is used only for advertised protocol-driven methods; confirmed configuration results/notifications are authoritative.

- `migration/runtime-restart-final-tests.log`: 9 real executable restart/auth-retry contracts, 1 correlated history status contract, 15 existing ACP contracts, and 3 shutdown contracts pass. The separately opt-in original JavaScript fixture is recorded in `migration/runtime-restart-original-fixture.log`.
- Contracts cover cold persisted identity/workspace/MCP, refreshed environment and old PID death, no failed-prompt replay, immediate and deferred queue ordering, new/failed process cleanup, response and notification model changes, and rejected handshake-auth bypass.
- Native sign-in dialog/recovery UI verification is owned by the corresponding GUI task and is not claimed by these core-process tests.

## Live ACP logout follow-up

`RuntimeSender::logout_session` sends `logout {}` on the existing actor/connection, validates negotiated `agentCapabilities.auth.logout != null`, returns `false` for an absent actor, and preserves the original unsupported/error behavior. An acknowledged logout emits the original needs-auth message and supportsLogout observation; validated auth metadata survives canonical persistence. The setup cache observation is best effort and preserves normalized methods/configuration without another agent probe. It does not copy raw advertised auth methods over inspected credential fields. A confirmed different model permits an explicit retry after established-session logout; same model and failed handshake remain blocked, and no prompt is replayed automatically.

`migration/runtime-logout-final-tests.log` records 15 real process restart/logout contracts and the installer contracts. This includes durable auth metadata, same PID reuse, absent/unsupported/error/connection-exit paths, no automatic prompt replay, explicit model-change retry, and normalized setup-cache retention. Fixture wire capture now writes complete records atomically and reads only newline-complete records during concurrent actor replacement. The separate ACP/status/shutdown regression run remains in `migration/runtime-logout-regressions.log`.

## Native print, Save panel, and real unresponsive recovery

The original BrowserTab `printPage` calls Chromium printing; downloads use the configured preferred path and optional native Save dialog. There is no original BrowserMenu “Save page” item to recreate. CEF 148 official bundled headers (`cef_browser.h`, `cef_download_handler.h`, `cef_request_handler.h`) were checked for those paths.

- Actual Chromium Print panel opened with page controls and was cancelled by ordinary Cocoa mouse events dispatched to its real Cancel button. Screenshot: `validation/browser-platform-home/native-print.png`; receipt: `native-dialog-receipt.json` in the same directory. No physical print job was submitted.
- The native download Save panel opened, but its separate AppKit XPC service did not accept this locked Mac's bridge/external input. Neither Save nor Cancel completion is claimed. The screenshot displayed the home directory despite the requested full configured download path; default-folder equivalence remains an explicit unresolved boundary. The stalled isolated helper was terminated for cleanup, which is not reported as a successful user cancellation.
- A genuine mouse click executing a 25-second page input handler triggered CEF `OnRenderProcessUnresponsive` and then `OnRenderProcessResponsive`. The helper and same tab survived, the DOM recovered and repainted. `validation/browser-unresponsive-home/receipt.json` records the events. The BrowserService integration additionally verified the durable original `app.renderer_crash` diagnostic record (`migration/browser-unresponsive-integration.log`, `validation/browser-unresponsive-integrated-home/logs/backchat.log`).
- The older hang test blocked a DevTools evaluation, which can suppress the input hang monitor. The reproducible example now blocks the real input handler. CEF's official contract requires an input acknowledgement missing for at least 15 seconds.

All of these probes used task-owned roots and mock keychain. Owned browser PIDs 45306 and 47351 were stopped; no root validation application, user browser, Safari account flow or delivery artifact was modified.

## Native long-frame observation

The GPUI window now optionally observes active input-handler and layout/render work, with a 100ms inclusive reporting threshold. The observer is absent by default in GPUI; Backchat installs it per window, supplies original static router IDs, and releases it on window destruction. It does not run a polling timer or count idle/display-sleep gaps. Frame-boundary reset, nested draw de-duplication and explicit disconnect are covered by three native observer tests.

`ui.long_frame`, `backchat.renderer`, service identity, original duration/blocking rounding and route labels are preserved. The exact original TypeScript `traceLongFrames` generated 160 differential cases for threshold boundaries, omitted fields, stable longest-script selection, truncation and route attributes; all pass (`native/scripts/frame-oracle.mts`, `migration/native-frames-oracle.log`). Native observations explicitly use `scripts:0`, `invoker_type:native`, Rust function attribution and a separate native task count. They do not claim JavaScript script attribution. Like the source renderer, local summaries remain enabled while OTLP export is off; the existing opt-in export gate is unchanged.

The real GPUI instrumentation fixture deliberately spends 140ms in first render and 140ms in an ordinary button click handler. Observed spans were 148.747ms render and 144.316ms input; the screenshot shows the button incremented once. The input was sent through normal `Window.dispatch_event` mouse events and the actual layout/render/present pipeline, not a direct button-handler call. An idle observation interval emitted no extra spans. Receipt/screenshot: `validation/native-frame-verified-home/receipt.json` and `measured-input.png`. PID49382 exited normally; no delivered app was replaced. A first Cocoa-only click did not reach this locked-Mac GPUI fixture and is not counted as successful input evidence.

Native metrics measure active input/layout/render duration. They are a native diagnostic counterpart, not Chromium's Long Animation Frames implementation: GPU completion, independent asynchronous UI tasks outside these hooks and browser JavaScript timing are not inferred. Core attribute/local-log tests pass in `migration/native-frames-core-tests.log`; observer nesting/idle/disconnect tests pass in `migration/native-frames-desktop-tests.log`.

## Browser metadata and native Save directory follow-up

The pinned source `browser-webview-events.ts` fetches favicons in the page context with credentials, accepts 1–262144 bytes, normalizes non-image MIME types to `image/x-icon`, and silently falls back on failure. `browser-history.ts` retains prior metadata when an update is empty or exceeds 8192 UTF-16 code units. Rust now preserves these rules, JavaScript whitespace/title trimming, first-valid candidate selection, navigation clearing, side-workspace persistence, and native tab/recent-page icon rendering. Real ICO/unknown-image encodings are decoded into pixels for GPUI rather than treated as external image URLs.

Actual comparison against the exact original binder running in an isolated Electron BrowserWindow exposed CEF's cached prior-favicon callback after navigation. The CEF callback is now reconciled against current document icon candidates before the original fetch rules run. Five real native GPUI mouse-driven CEF navigations (credentialed PNG with non-image MIME, missing icon, oversized icon, empty icon, inline SVG) exactly match original live Electron title/favicon outputs. Evidence: `validation/browser-metadata-home/{receipt,live-original-comparison,original-electron-receipt}.json`, `valid-favicon.png`, and `recent-icons.png`. The first stale-icon run failed and was not counted. An existing history icon is intentionally retained on an empty later metadata update, matching the original history contract. In addition, 47 original function calls and two focused native boundary tests pass.

The Save default-folder boundary reported above was investigated with a real original Electron panel. Original `setSaveDialogOptions({defaultPath})` showed the configured `downloads` folder; CEF received the same correct full path but displayed the user's home folder. The Rust download/screenshot path helper now also trims configured directories and normalizes filenames/path segments exactly like the original (96 captured original-function cases). On macOS, only Backchat-managed download Save requests use an asynchronous `NSSavePanel` with explicit directory URL and filename, no Tags field, and the official CEF `FileDialogCallback` continuation. Upload and other file API dialogs remain on CEF. The corrected real panel visibly shows `downloads`: `validation/browser-save-fixed-home/native-save-fixed.png`, compared with `validation/browser-download-defaults-home/original-save.png`.

Save/Cancel **completion remains unverified** on this locked Mac: the separate AppKit service exposes no AX children and did not complete an ordinary injected mouse click. No `performClick`, direct approval handler, or manufactured Save result was used. No downloaded file was approved. The isolated helpers were stopped for cleanup (exit 0), not counted as user cancellation. Exact receipt: `validation/browser-save-fixed-home/receipt.json`. Owned process cleanup is recorded in `validation/browser-metadata-home/cleanup.json`; the delivered app/zip were not changed.

Validation logs: `migration/agent-update-core-final-tests.log`, `browser-metadata-ui-tests.log`, `browser-metadata-check.log`, `browser-native-save-build.log`. Reproducible source fixtures: `native/scripts/browser-{metadata,download}-oracle.mts` and corresponding core integration tests. Official pinned CEF callback documentation is in `dependency-cache/cef148/include/cef_dialog_handler.h`; the native asynchronous Save pattern also follows the pinned GPUI macOS `prompt_for_new_path` implementation.
