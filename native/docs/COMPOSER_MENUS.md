# Native composer menu parity

Baseline: the preserved `ComposerSessionControls`, `RuntimeLocationControl`, `ComposerProjectControls`, `ComposerSearchableSelectMenu`, and `GroupedCommandMenu` source implementations. The native controls use GPUI, actual ACP configuration requests, and the existing project/workspace/account services.

Implemented and checked:

- Nested Run → Harness / Model / Fast menus, provider headings and hints, source 280 px shell, bounded lists, collision-aware placement, and content-height filtering.
- Exact cmdk 1.1.1 scoring and original group-preserving ranking: 384 original score cases and 24 original grouped search cases.
- Search autofocus, up/down and Home/End movement, Enter selection, Escape dismissal and focus return, checked state, and disabled controls.
- Project, runtime and workspace footers use the same menu shell and 6 px trigger gap. Existing local sessions retain disabled project/workspace labels.
- Model summary is capped at 140 px and exposes a tooltip only when actual shaped text exceeds that width. Source project icon identity and further auth-dialog work are tracked separately.
- Configuration becomes agent-authoritative after initialization. A live native test found and fixed stale draft values masking a later `session/set_config_option` response. Draft overrides seed initialization and cannot override a ready session's confirmed values.

Reproducible evidence in the task workspace:

- `validation/check-composer-menu.py` → `validation/composer-menu/menu-receipt.json`: 13 native pointer/keyboard cases.
- `validation/check-composer-acp.py` → `validation/composer-menu/acp-receipt.json`: real ACP child, real prompt in a Git project, config value unchanged during a 400 ms server delay and updated after the response, disabled existing-session footer.
- `validation/composer-menu/native-grouped-model.png`: actual native screenshot.
- `native/scripts/capture-composer-menu-oracle.mts` regenerates `native/fixtures/composer-menu-search.json` directly from the original source and installed cmdk package.

The original capture test named “model picker panel height stays fixed” actually asserts shrinking; its final empty-result expectation also conflicts with the source CSS's explicit `list-height - 16px` minimum empty height. The native implementation retains the source empty-height rule and verifies shrinking with a real one-item result instead of changing the design to satisfy the conflicting capture assertion.

This record does not claim complete composer or application equivalence. Session authentication recovery is being integrated and validated separately. Original removed-project browser-storage migration, automatic last-directory restoration, and every provider's production sign-in remain outside these menu receipts.
