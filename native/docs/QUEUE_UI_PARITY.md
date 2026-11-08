# Composer queue parity

The authority is the checked-out `src/renderer/src/components/chat/ComposerProgress.tsx`, including its installed styles. The original queue has independent row editors, an explicit Save button, and Enter form submission. Escape and blur retain those editors. The grip is decorative; it does not implement dragging.

`app/progress_ui.rs` now preserves those behaviors and the original control order: adjacent up/down moves, capability-gated Steer, edit, remove. Empty trimmed drafts disable Save; valid updates trim their text. Editors use the original 12px/16px type, 28px input and 36px rows. The icon controls have the resolved original 28px targets, while Steer and Save are 24px high. All queue actions and inputs expose the original accessible names and session-owned callbacks, shared by main and side composers.

Evidence, in the task workspace outside the source checkout:

- `migration/original-queue-ui.json`: eight actual Electron states and five captured queue IPC operations.
- `validation/queue-ui/native-receipt.json`: eleven actual GPUI stages, including independent editors, Escape, blur, disabled empty Save, trimmed Chinese/emoji text, Enter, Save, reorder, steering and removal. AppKit Enter/Space events include both key-down and key-up.
- `validation/queue-ui/wire-receipt.json`: the fixture receives one held ACP `session/prompt` and one `_session/steering`; queued prompts do not leak into concurrent prompt requests.
- `validation/queue-ui/native-resting.png` and `native-editors.png`: direct window captures, manually inspected.
- `native/scripts/capture-queue-ui.ts` and task `validation/check-queue-ui.py`: reproducible original/native interaction scripts using isolated state.

The test adapter is an actual child process with negotiated steering and a held prompt. It validates transport/UI integration, not production provider authentication. This focused receipt does not establish universal visual equivalence, every remote queue path, or all route-unmount editor-state behavior.
