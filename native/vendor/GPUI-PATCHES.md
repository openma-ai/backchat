# Vendored GPUI 0.2.2

Source: the published `gpui` 0.2.2 crate from Zed. Original licenses and notices remain in `gpui/`.

Local changes:

1. macOS text system: resolve `.AppleSystemUIFont` through CoreText's system UI font API, then apply the requested variable weight. Preserve the complete native CTFont when recording fallback glyph runs. Using only its PostScript name or CGFont loses system-font optical/weight variations. Actual original Chromium text measurements are recorded in the migration font baseline; the native 14px weight-430 subtitle differs by about 0.011px across its complete measured line.
2. Test harness: expose `DispatchEventResult` and the existing window presentation path so the explicitly enabled native input-event harness can draw and receive real GPUI events while the test Mac's login window is frontmost. Production builds do not enable the harness by default.

These patches do not replace GPUI with a web view. The Chromium helper exists for embedded browser pages and MCP HTML applications, which were browser content in the original app as well.
