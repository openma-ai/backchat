# Complete-equivalence work remaining

The delivered checkpoint is `d4c50f0` (`delivery/Backchat Rust.app` and its ZIP). Keep that artifact unchanged while implementing and validating the next build. The original 2026-11-06 08:10 UTC deadline was missed. Scope remains complete original UI/UX, functionality, business rules, protocols and boundary behavior; a working checkpoint does not satisfy acceptance.

- [ ] Make long conversations skip offscreen layout, load earlier history in the original page sizes, preserve the reader's paragraph when prepending, remember per-session scroll position and follow new replies only as the original does. **Implemented and checked for the recorded fixture cases; full-case acceptance remains open.**
- [ ] Match streaming text pacing, completion geometry, activity collapse and route/loading transitions against the original.
- [ ] Restore rich Markdown edges, per-run typography, keyboard selection and selection dragging beyond the viewport; preserve selected text across offscreen rendering. **Implemented and checked for the recorded fixture cases; full-case acceptance remains open.**
- [ ] Complete remote queue editing, ordering and removal with the original controls and behavior; verify the clear operation without adding an unsupported button. **Implemented and checked for the recorded fixture cases; full-case acceptance remains open.**
- [ ] Implement and validate update download, integrity checks, install and restart handoff against isolated applications. **Implemented and checked for the recorded fixture cases; full-case acceptance remains open.**
- [ ] Make Dock/system Quit use the original confirmation and cleanup behavior; verify Cancel keeps local work alive and Confirm ends owned work. **Implemented and checked for the recorded fixture cases; full-case acceptance remains open.**
- [ ] Verify actual browser device-emulation controls, and finish native dialog, print/save and renderer-unresponsive cases. **Implemented and checked for the recorded fixture cases; full-case acceptance remains open.**
- [ ] Match remaining settings, composer and menu layouts, search, keyboard focus, viewport fitting and loading states across all themes.
- [ ] Verify the complete original UI case inventory, accessibility, window/platform behavior and interactions between features; retain explicit Pending/Partial status until there is evidence.
- [ ] Complete production account/authenticated task validation through the intended host login flow. Record missing login prerequisites precisely; fixture contracts are separate evidence.
- [ ] Complete remaining file-preview cases. The pinned Rust TextMate renderer,255 original language/theme cases, actual light/dark file rendering, tabs and sticky gutter have dedicated evidence in FILE_SYNTAX_PARITY.md; this does not close the full file-view inventory.
- [ ] Build and launch a new, separately named app after the related checks pass, then update the functional comparison and evidence. Preserve the earlier checkpoint and original user data.

Progress evidence belongs with each implementation. Do not rerun unrelated suites merely to increase a test count. The existing baseline and original defects remain documented in DELIVERY.md and the feature matrices.


## Current concrete follow-ups

- [x] Preserve user-input sections outside collapsed process groups, and compare waiting/single-group/compaction liveness against the recorded original AgentUITurnView cases (2,943 projection cases,7 original UI stages and8 real native ACP stages; TRANSCRIPT_PROCESS.md).
- [x] Match recorded Settings traversal (22 forward/12 backward destinations), filtering/Enter navigation, route focus and full Enter/Space link behavior. Sidebar rows/search bounds and wide/narrow heatmap scrolling have real native/source measurements. Other Settings controls remain open.
- [x] Resolve original Shiki regex/theme/load-order behavior through the pinned Rust tokenizer and compare recorded native file previews; preserve the documented warm original V8 discrepancy and fresh-process results.
- [ ] Complete remaining sidebar hover/focus washes, settings/update affordances, theme/menu/overlay details. Recorded auth AX isolation and live macOS backdrop material now pass; generic dialog focus/zoom and remaining surfaces are separate cases.
- [x] Exercise recorded compaction summary/error states and process grouping through actual native controls/ACP. The source/native53px summary expansion, full Enter/Space pairs, closed AX subtree and process cases have receipts; this is not a blanket transcript acceptance.
- [ ] Validate native Save dialog actions/default-directory behavior when the actual macOS panel can receive input; do not label Print Cancel evidence as Save evidence.

Newest related checks: `migration/disclosure-followup-animation-check.log` passed actual width/motion/anchor/retention/hidden-child checks after correcting collapsed top-margin measurement. `migration/native-focus-after-visuals.log` passed50 original focus destinations. `migration/native-focus-visuals.log` passed real rings, exact sidebar targets, pointer-cleared focus indication, and Settings shortcut/Escape. Screenshots and receipts are in `validation/native-focus-*`. The original disclosure motion capture now removes the E2E helper's zero-duration stylesheet before measuring motion.

Latest keyboard/compaction evidence: `migration/native-settings-geometry-check.log`, `migration/native-activity-scroll-ui.log` and `migration/native-compaction-check.log` pass the recorded native cases. The heatmap has the original9px wide-window overflow and96px overflow at960px window width; ArrowRight steps40→80 and ArrowLeft returns40. Enter/Space down+up were checked: GPUI's automatic key-up click is suppressed only for controls whose HTML timing is handled by the application, preventing duplicate activation. Compaction summary expansion adds53px in both implementations, retains text-only Unicode summary blocks, and hides closed contents from accessibility.

Concrete next additions: original topbar-specific menu/title normalization and external-source badge; remaining responsive Settings scroll surfaces; auth modal semantics/backdrop; native Save confirmation; production sign-in. Runtime restart notice work is in progress and must retain both successful and failed-retry cases.

Continuation evidence: `TOPBAR_PARITY.md` records source title normalization, distinct Topbar actions, original/native keyboard cases, Rename geometry/AX/save/cancel and corrected typed EndSession. `PROTOCOL_INSPECTOR.md` records retained raw-event replay, source-sized viewport, selection and independent nested horizontal/vertical scrolling. `AUTHENTICATION.md`, `EMOJI_FONT_PARITY.md`, and `BACKDROP_FILTER_PARITY.md` contain the new real-process, font and Metal checks. Native Sonner interaction, scheduled archive source failure semantics, remaining responsive Settings, full menu inventory, native Save and production sign-in remain active follow-ups.
