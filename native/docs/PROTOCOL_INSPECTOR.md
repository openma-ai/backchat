# Protocol events and hidden internal activity

The native transcript follows Backchat `RawEventInspector.tsx`, `agent-runtime-adapters.ts`, `session-plan.ts`, and the `ChatTurn.tsx` integration order. It recognizes the original extension-request, extension-notification and MCP-notification event classes, including their canonical vendor/raw envelopes and legacy update wrappers. Method, type, status, error and the full JSON payload remain available in the expandable process. A turn containing only raw events still has process content.

Codex review filtering uses the original structured review fields and provider identity. Routine in-progress/approved internal reviews are hidden only from presentation; failed, denied and cancelled reviews remain visible. A normal tool named “Guardian Review” is not hidden. Filtering precedes interruption settling. All source tools and events remain in persistence and the semantic projector; cold replay reapplies the same presentation rule.

Plan documents use the original markdown/URI normalization. The exact Claude `ExitPlanMode` fallback is retained and its source tool is hidden only when it supplies the rendered plan document.

The GPUI inspector preserves source metadata whitespace collapsing, 11px text with inherited 24px leading, the 256px payload height limit, selectable payload contents, and scrollable overflow. Payload text opts into Unicode word-boundary wrapping with Chromium's printable-ASCII compatibility rules. Ordinary GPUI text, Markdown and existing selection callers keep their previous wrapping behavior; layout cache keys distinguish the policies.

## Evidence

- `scripts/protocol-inspector-oracle.mts` evaluates original source functions. `fixtures/protocol-inspector.json` contains 369 raw-event cases, 186 internal-review cases and 72 plan-document cases; all match the Rust port.
- Core tests also confirm that recording inspector events leaves the semantic projector snapshot unchanged. A desktop regression confirms filtering leaves the stored/source tool list untouched.
- Actual original Electron capture: `scripts/capture-protocol-inspector.ts`; task receipts `validation/protocol-inspector/original.json` and `original.png`.
- Actual native app and real isolated ACP child: raw-only supplemental content, Unicode/error payloads, structured review filtering, expandable actionable tools, and cold reopening. Receipts are `validation/protocol-inspector/native-sections.json`, `receipt.json`, `cold-reopen-receipt.json`, `native-geometry.json` and `native.png`. These checks use fixture credentials/data only and do not establish production authentication.
- `scripts/capture-pre-wrap.ts` captures actual original browser character positions. `examples/pre_wrap_oracle.rs` compares native CoreText/GPUI positions and verifies that alternating wrapping policies cannot contaminate the default layout cache. All 8,836 printable-ASCII pairs match. All 30 Unicode/JSON cases also match after correcting the Apple Color Emoji fallback sizing. See `migration/native-pre-wrap-emoji-fixed.log`.

- Actual native pointer/keyboard interaction checks reproduce the original 704×722 card, select the exact full Unicode JSON payload, and horizontally scroll a long token without moving the outer chat. `validation/protocol-inspector/interaction-receipt.json` records the geometry and text positions.
- A second real fixture turn verifies the 256px payload cap, independent vertical (120px) and horizontal (100px) scrolling, unchanged parent bounds, and the 1,608px bottom limit. The raw event remains byte-for-byte equivalent as JSON. Receipt: `validation/protocol-inspector/scroll-receipt.json`; log `migration/protocol-inspector-scroll.log`. The native nested-overflow sizing/containment API is opt-in; default GPUI scrolling is unchanged.

Official ACP [extension methods](https://agentclientprotocol.com/protocol/v1/extensibility) and [prompt lifecycle](https://agentclientprotocol.com/protocol/v1/prompt-turn) were checked for the fixture; underscore-prefixed custom notifications retain standard JSON-RPC notification semantics.

These receipts cover these specific behaviors, not complete application equivalence. The previously delivered checkpoint bundle/archive are unchanged.
