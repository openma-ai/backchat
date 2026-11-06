# Native layout and theme contracts

Original reference: `../../src/renderer/src/styles/index.css`, `components/shell/AppShell.tsx`, `components/shell/PageScaffold.tsx`, `components/chat/HomeSuggestions.tsx`, `pages/NewChatPage.tsx`, `pages/settings/Appearance.tsx`, `lib/text-roles.ts`, `themes/*.theme.ts`. `layout-token-baseline.json` captures 315 computed CSS variables plus actual element bounds for light/dark at 1280×820, 1024×768 and 720×480. Source values, scoped overrides and relationships take precedence over visual estimates.

## Layers

1. **Original theme definitions**: all six plugins in native `assets/themes.json`, with original declarative presentation and 15 assets. `scripts/export-themes.cjs` produces this data from source; no JavaScript executes in the desktop UI.
2. **Semantic color roles**: `theme.rs` maps canvas/panel/raised/inset/field/selected, primary/muted/subtle/faint/disabled text, resting/active/hover/open controls and status colors. Compatibility aliases share these same values; there is no second hand-maintained palette. Faint and disabled roles use the original rounded sRGB contrast search. The original TypeScript is executed by `export-theme-roles.cjs` and its 12 results are compared by Rust tests.
3. **Layout roles**: `layout.rs` provides shell, controls, typography, sidebar, composer and home contracts with one zoom multiplier. Theme sidebar width and home-composer width flow through the same contract. Scoped sidebar navigation height is 28px although the unscoped row token is 24px.
4. **Native components**: app shell, sidebar, composer, shared controls, theme selectors and home content consume roles. New panels should use `self.layout()` and `self.theme.surface/text/control/feedback` instead of independent values.

## Consolidation

`LayoutTokens::new` has one 2px spacing unit, one 1px hairline, one control size and one icon size. Shared 6px stage/section gaps, 8px control radii/insets, 14px icons/body text and 28px control/navigation heights reuse those primitives. Composer height, footer gap, action inset, frame inset, sidebar footprint and nested-row indentation are derived relationships rather than duplicated literals. Surface and text names intentionally remain semantic aliases: two roles sharing a value in Backchat Dark may differ in another original skin. No extra global token layer or separate palette was added.

## Relationships preserved

| Contract | Resolved original value |
|---|---:|
| Stage band | 6px |
| Sidebar panel / default footprint | 240px / 246px |
| Navigation row / icon / icon–label gap | 28px / 14px / 6px |
| UI text / leading / weight | 13px / 20px / 430 |
| Compact control / padding / radius | 28px / 6px / 8px |
| Composer frame / inline inset / card | 768px / 14px / 740px |
| Composer resting height | 2×1 border + 2×10 padding + 3 body offset + 45 body + 6 section gap + 28 toolbar = 104px |
| Composer footer inset / gap | 11px / 5px |
| Shared composer/chat icon rail | 14 frame + 11 action edge + 14 half-control = 32 content inset + 7 half-icon = 39px |
| Home suggestion container / gap | 672px / 12px |
| Home suggestion count | 4 above640px; 3 at481–640px; 2 at≤480px |
| Home card padding / internal gap | clamp(12px,2% container,18px) / clamp(10px,2% container,18px) |

## Validation limits

Cargo compilation proves API consistency, not visual equivalence. Live native window captures and original captures must be compared after each layout change, including minimum size, zoom and every skin. Native semantic colors and default shell/composer geometry now have explicit source contracts; this does not imply every panel, animation, native accessibility behavior or theme composition is already equivalent. Existing local measurements and screenshots remain separate evidence in `validation/`.

## Native window controls and sidebar tracks

`native_chrome.rs` ports `src/main/index.ts::syncTrafficLight`, retaining native AppKit button sizes and spacing. Its positions derive from the same sidebar icon rail used by rendered rows. At100% the icon center is29px and the native button origin is(23,19). Zoom changes use `round(iconCenter−6)` and `floor(toggleCenterY−7)`; the collapse anchor is `30×zoom+60` so the60pxnative button reservation does not scale. Fullscreen skips native relocation, matching the original platform constraint. A render after resize rechecks actual native button frames instead of caching only zoom.

The36px sidebar spacer is independent of the38px general stage header. Row geometry: surface inset7px, row padding8px, icon track14px, gap6px, label flexible, trailing action16px, double trailing36px; nested rows advance20px. The New chat row has the source-specific52px trailing track with search occupying its last24px target. Footer settings uses the source4px track gap and6px label padding. `migration/sidebar-grid-baseline.json` records actual Chromium bounds, not inferred screenshot positions.

The window controls remain platform controls. The fixed sidebar/history controls are rendered separately from sidebar contents, so collapsing the sidebar does not move them. The native window spacer supports native move and double-click zoom. Existing generalized settings navigation and incomplete custom chat section behavior are still tracked separately in the parity inventory; matching the grid does not imply all sidebar behaviors are complete.

Settings page top is a separate semantic token: original AppShell without a topbar uses a 36 px drag row plus the 6 px stage inset, then ContentPage adds 8 px. Actual original About heading bounds start at y=50 and the version card at y=114. It must not use the unrelated 38 px `--top-row-h` token.
