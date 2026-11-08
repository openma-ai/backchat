# System font tracking and kerning

The native text renderer uses the original system family, variable weight, and fallback mapping. It must also preserve standard font kerning when CSS letter-spacing is normal.

A measured Settings difference exposed a CoreText API mismatch: `kCTKernAttributeName = 0` explicitly disables standard kerning. It widened **Tasks**, at 11px/430, from the original 29.75px to 31.08085px. The macOS shaping adapter now uses `kCTTrackingAttributeName`, CoreText's documented letter-spacing attribute. A zero value preserves kerning; writing zero explicitly also prevents tracked text from leaking into the next plain run. Nonzero tracking remains part of CoreText shaping, wrapping and caret geometry, rather than a painted-glyph adjustment.

The system family, optical selection, variable weight, fallback, colors and font sizes were not changed by this correction.

## Evidence

- Actual original Electron Settings DOM ranges and CDP platform-font records: task `migration/original-settings-font.json`. Both labels use `.SFNS-Regular` with the source's requested weight.
- 320 original/native measurements across sizes 11/12/13/14/24, weights 400/430/500/600, normal/−0.28px tracking and eight representative UI strings: `migration/ui-font-parity.json`. Maximum measured width difference: **0.06354px**. This is a measured tolerance, not a pixel-identical claim.
- Tasks now measures 29.74613px against original 29.75px; Back to app measures 72.27242px against original 72.28125px.
- `validation/font-tracking.swift` independently compares default kerning, explicit zero kerning and tracking. The macOS SDK `CTStringAttributes.h` documents the same distinction.
- Source/native capture entry points: `native/scripts/capture-settings-font.ts`, `examples/settings_font_metrics.rs`, task `validation/check-font-metrics.py`.
- Actual GPUI home and Unicode-selection captures: task `validation/native-font-home.png`, `native-font-selection.png`. Twelve forward/backward mouse-selection keyboard cases match the original mouse-selection oracle; Chinese and emoji glyph positions select `中文 emoji 🚀` intact. Receipt: `validation/native-font-selection.json`.

These results apply to the current Mac/font installation. Other platform fonts and OS versions require their own source/native measurements. The font test intentionally distinguishes mouse-origin selection from programmatic `Selection.setBaseAndExtent`, whose first Shift-arrow behavior differs in Chromium.
