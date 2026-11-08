# Native modal backdrop material

The original `src/renderer/src/components/ui/dialog.tsx` uses a 4px Gaussian backdrop blur plus a black 10% overlay. Its foreground dialog remains sharp. The native macOS renderer now implements this with public Metal APIs and live frame contents.

## Implementation

- `vendor/gpui/src/scene.rs`: an ordered backdrop-filter primitive creates a read barrier. It preserves ordering even inside nested paint layers, and participates in scene replay and subtree scaling.
- `vendor/gpui/src/window.rs`: `paint_backdrop_blur` and `paint_backdrop_filter` paint the clipped filter during the normal paint phase. Sigma is in logical pixels and scales with the display.
- `vendor/gpui/src/platform/mac/metal_renderer/backdrop_blur.rs`: two separable Gaussian compute passes use paired linear texture samples, premultiplied RGBA16F intermediates and clamp-to-edge sampling. The material is composited before subsequent foreground primitives.
- `shaders.metal`: the actual GPU kernel and material composite. The current drawable is sampled; no captured image, screenshot substitution, private AppKit API or CPU bitmap processing is involved.
- `crates/backchat-desktop/src/backdrop.rs`: shared `dialog_backdrop()` helper. Add it as the **first child of a transparent positioned overlay**, replacing the old separate black background. It creates no input hitboxes.

Blur and tint are composited **together**, then the parent element opacity is applied. This preserves source group-opacity semantics halfway through an opening/closing fade. Applying half-opacity independently to blur and tint gives a different result. The helper does not itself own open/close state or animation timing.

## Actual verification

`native/scripts/capture-backdrop-blur.ts` captures the original Electron/Chromium `backdrop-filter:blur(4px)` at full and 50% opacity. `examples/backdrop_probe.rs` draws the same geometry through real GPUI/Metal at 1280×800, including nested paint layers, then inverts its live background and removes the filter.

Workspace evidence:

- `validation/original-backdrop.png`, `original-backdrop-half.png`.
- `validation/native-backdrop-{0,1,2,3}.png`: real window captures, not simulated images.
- `validation/native-backdrop-receipt.json`: actual window, dimensions and phase receipts.
- `migration/backdrop-pixels.jsonl` and `backdrop-parity.json`: **260 sampled horizontal/vertical profile values**, full and 50% opacity, differ by at most **1/255** per channel from Chromium. Tint, clipping, sharp foreground and live background inversion also pass.
- `validation/check-backdrop.py`, `blur-pixels.swift`, `compare-backdrop.py`: reproducible assertions using public macOS window capture/ImageIO. The probe is stopped after capture.
- `migration/backdrop-build.log`: full desktop check passes.

This validates the macOS material, not every modal lifecycle or platform. Source 100ms opening/closing animation timing and dialog focus/lifecycle remain owned by each dialog integration. Linux/Windows retain the tint until their GPU backends gain the corresponding filter primitive; they are not claimed equivalent. Retina scaling is implemented through scaled sigma and device textures, but this receipt was captured at display scale 1.

Dialog lifecycle and focus states are now covered separately by [DIALOG_FOCUS_PARITY.md](DIALOG_FOCUS_PARITY.md); the actual pinned original CSS emits no dialog fade/scale animation.
