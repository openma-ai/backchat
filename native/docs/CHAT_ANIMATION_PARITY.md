# Native chat status animations

The implementation in `chat_animation.rs` follows original `ShimmerText.tsx`, `ChatDisclosureChevron` and the installed Backchat/common CSS. It does not replace the requested full UI parity audit.

- Shimmer uses the original 240% background width, 35/50/65% stops and 1600ms linear sweep. A scoped GPUI glyph-mask gradient performs continuous interpolation inside the real native font atlas; no webview or raster-text replacement is used.
- Reduced motion removes shimmer and uses muted text. Composer pending probes expose a polite native accessibility Status node; ordinary activity labels remain readable labels.
- Disclosure chevrons use the original 20px slot and 16px SVG, rotate over 150ms with cubic-bezier(.4,0,.2,1), and preserve mid-transition reversal shortening. Nested collapsed chevrons are hidden until pointer hover or keyboard focus-visible. Mouse-only focus does not expose them. Process-header chevrons stay visible. Disabled controls do not receive hover foreground.
- Loader 2 rotates once per 1000ms, slowing to 5000ms under the original reduced-motion rule. Tool pulse follows 2000ms cubic-bezier(.4,0,.6,1), opacity 1→.5→1; reduced motion disables pulse entirely.
- The capture script removes the E 2E helper’s animation-duration:0s override before sampling. Its normal/reduced CSS values and rotation matrices are committed in `tests/fixtures/chat-animations-original.json` and checked by `cargo test -p backchat-desktop --bin backchat-desktop chat_animation::`.

Actual native rendering was exercised by `examples/chat_animation_probe.rs`. Task receipts are `validation/native-animation-receipt.json`, `native-animation-light.png`, `native-animation-dark.png`, and `native-animation-probe.log` (real AX Status/polite tree). The probe exited cleanly. The receipt proves real Metal gradient rendering in both themes and shared icon rendering; it does not by itself verify every integrated activity-row state.

Metal, WGSL and HLSL sprite layouts were updated consistently. Runtime shader rendering was verified on macOS only; Linux and Windows shader execution remains unverified. The ordinary solid glyph/SVG path is selected when gradient half-width is zero.
