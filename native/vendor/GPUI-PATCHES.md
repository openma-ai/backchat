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

8. Mixed native text runs: optional per-run `font_size` participates in CoreText font creation, cache identity, measured line metrics and glyph rasterization. `InlineTextBox` adds real leading/trailing advances (without inserting text), rounded backgrounds and positioned inline baselines. Markdown code is 13px Menlo/400 with inherited -0.28px tracking, 3.25px padding per edge, and a 3px radius. Selecting part of a code span divides its padding only at the original outer edges, preserving width and UTF-8 indices. CoreText explicitly sets zero tracking on each run so a newly appended attributed run cannot inherit its predecessor's nonzero tracking. Actual mixed-font, Unicode/emoji, wrapping and selection-width checks are in `examples/inline_metrics.rs`. Per-run font-size shaping has been validated on macOS; Linux/Windows shaping still needs platform-specific completion and validation.

### Optional native frame observation

`frame_observation.rs` plus narrow `Window` draw/input/complete-frame hooks provide an optional observer for active native UI work of at least 100ms. No callback is installed by default, so other GPUI consumers pay no timing/allocation cost. Backchat installs the observer for its original `ui.long_frame` diagnostics, with explicit native attribution and no idle-time accounting. Nested input/draw scopes are not double counted; completion resets each frame and disconnect suppresses active scopes. This is not a replacement for Chromium's Long Animation Frames API or a GPU profiler. Three observer contracts and a real GPUI slow-render/slow-input fixture are recorded in `PLATFORM_PARITY_VALIDATION.md`.


### Focus modality and text-mask effects

`Window::parent_element_focus_handle` exposes the real prepaint focus owner for the native accessibility adapter. `Window::keyboard_focus_visible` and `InteractiveElement::focus_visible` allow pointer focus to remain semantically focused while drawing a ring only for keyboard/assistive navigation. Backchat supplies modality through ordinary input dispatch; synthetic button activation restores keyboard modality afterward. Native Tab/Shift+Tab, AX actions, pointer dismissal and Settings route recovery are exercised in the isolated app.

A scoped text-mask gradient travels through the glyph scene/shaders, leaving ordinary glyph rendering unchanged. The original shimmer uses the actual shaped glyph atlas and a continuous gradient rather than per-character color approximations. Actual Metal light/dark captures and original CSS timing samples are recorded in `validation/native-animation-*`; non-macOS shader runtime validation remains pending.
