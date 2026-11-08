# Dialog material, focus and lifecycle parity

The authoritative UI is the installed original renderer, including its generated CSS, rather than the animation class names in `ui/dialog.tsx` alone.

## Original behavior captured

`native/scripts/capture-dialog-lifecycle.ts` launches the original Electron application and removes only the E2E helper's animation-disabling stylesheet before measurement. It records DOM mutations, animation objects and computed styles on Rename and agent authentication dialogs, with normal and reduced motion.

All eight open/close cases have `animation-name: none`, `transform: none`, `opacity: 1`, and no Web Animation objects. The generated CSS does not define the referenced `animate-in`, `animate-out` or zoom animation utilities. Close removes the nodes directly; in this run the observed click-to-removal intervals were 1.7–10.2 ms. These are measurements, not a timing guarantee. The native implementation therefore keeps direct mount/unmount; it does not invent a 100 ms fade, scale or closing-presence timer.

The original focus oracles capture both light and dark themes:

- Rename input: 2 px `border-strong` ring on automatic, pointer and keyboard focus.
- Buttons: keyboard-only 3 px `border-strong / 50` ring and a 1 px focus border. Pointer focus does not gain the button ring.
- Authentication credential field: no extra ring; its border changes from current foreground color to `border-strong`. The original `border-border-subtle` class has no generated rule, so its resting border is currentColor.
- Dialog surface: `bg-popover` resolves to the main canvas, with a 1 px foreground/10 outer ring. Rename's field uses `bg-surface / 60`.
- Button backgrounds obey `background-clip: padding-box`, including the source's primary focus-border composition. Ghost hover uses the muted surface, at 50% in dark mode.

The shared native material and paint helpers are in `crates/backchat-desktop/src/backdrop.rs`. The actual blur uses the live Metal scene; see [BACKDROP_FILTER_PARITY.md](BACKDROP_FILTER_PARITY.md).

## Native validation

The probes use isolated application bundles and data roots, real GPUI mouse/key dispatch, and the actual native accessibility provider. They never access production credentials or change the previously delivered package.

- `validation/check-dialog-focus.py`: automatic/pointer input focus, full Tab key down/up through Cancel → Save → Close, and Escape restoration at the four source menu zoom levels 1.0, 1.15, 1.3 and 1.5, in both themes.
- `validation/check-auth-focus.py`: real fixture-advertised credential form, field focus, footer button traversal and Escape restoration in both themes.
- `validation/compare-dialog-focus.py`: rendered pixel profiles at input/button focus edges, plus source/native dialog geometry. The source uses `BrowserWindow.webContents.setZoomFactor`, not CSS zoom. Native dimensions are rounded by GPUI; the observed maximum dialog-bound difference across the four zooms is 0.813 physical pixels.

Evidence is retained in `migration/original-dialog-lifecycle.json`, `original-dialog-focus.json`, `original-dialog-zoom.json`, `original-auth-focus.json`, `dialog-focus-parity.json`, `native-dialog-final-validation.log`, and the `validation/native-dialog-focus-*` / `validation/dialog-auth/native-*-focus.json` captures.

## Limits still tracked

These tests establish the measured dialog lifecycle, material, resting/focused surfaces and Rename zoom geometry. They are not a claim that all Backchat dialogs or all UI/UX are equivalent. Auth's remaining responsive/zoom behavior and source color-transition timing are separate outstanding acceptance items. The shader blur proof is macOS-only; the other GPUI rendering backends retain tint until a corresponding blur implementation is verified. Actual Retina-scale sampling is also still pending.
