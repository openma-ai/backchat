# Vendored GPUI 0.2.2

Source: the published `gpui` 0.2.2 crate from Zed. Original licenses and notices remain in `gpui/`.

Local changes:

1. macOS text system: resolve `.AppleSystemUIFont` through CoreText's system UI font API, then apply the requested variable weight. Preserve the complete native CTFont when recording fallback glyph runs. Using only its PostScript name or CGFont loses system-font optical/weight variations. Actual original Chromium text measurements are recorded in the migration font baseline; the native 14px weight-430 subtitle differs by about 0.011px across its complete measured line.
2. Letter spacing: carry CSS-equivalent tracking through text styles, runs, shaping/cache keys and CoreText `kCTKernAttributeName`. Actual Chromium/native comparisons at -0.28px differ by 0.021px for the measured English line and 0.00054px for Chinese; emoji fallback remains separately measured.
3. SVG color: inherit the surrounding text color when an SVG has no explicit color, as original icon controls do.
4. macOS monospace: resolve `.AppleSystemUIFontMonospaced`/`ui-monospace` using the public AppKit `monospacedSystemFontOfSize:weight:` API. Direct hidden SF Mono name lookup silently substitutes a proportional font on the test macOS.
5. Backchat CJK fallback: the original local `Backchat PingFang` font-face mapping uses Regular at 400, Medium at 430/500 and Semibold at 600+. Apply that cascade to the default system UI family when no explicit fallback is supplied; CoreText’s implicit fallback otherwise selects Regular at 430.
6. Test harness: expose `DispatchEventResult` and the existing window presentation path so the explicitly enabled native input-event harness can draw and receive real GPUI events while the test Mac's login window is frontmost. Production builds do not enable the harness by default.

These patches do not replace GPUI with a web view. The Chromium helper exists for embedded browser pages and MCP HTML applications, which were browser content in the original app as well.

7. `app.rs`: allow up to 10 seconds for registered application quit futures. The original application waits for agent/PTY termination, the local control socket and durable event/telemetry flush; GPUI's 100 ms default can exit before that barrier finishes. Quit confirmation occurs before these futures run.
