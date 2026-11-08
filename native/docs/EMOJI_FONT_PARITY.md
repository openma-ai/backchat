# Emoji fallback and wrapping

The original Electron font oracle confirms AppleColorEmoji for emoji in both the actual Backchat UI font stack and Menlo. CoreText's system cascade instead chooses `.AppleColorEmojiUI`, whose advances differ. Even the ordinary AppleColorEmoji face applies size-dependent tracking: at 11px its default crab glyph advances 15px, while Chromium advances 14px. This changed the 48px pre-wrap break of `🦀 café`.

The native macOS text system now substitutes the original AppleColorEmoji face and selects its zero optical-size metrics through the **public** `kCTFontOpticalSizeAttribute` API. The actual point size remains unchanged. This is applied to the attributed fallback runs **before final CoreText shaping**, so line widths, clusters, caret positions, selection and wrapping share one result. The same native font identity is retained for rasterization. No private descriptor strings, per-character offsets, or fixed pixel deductions are used.

AppleColorEmoji's public `trak` table contains a zero adjustment at optical size zero. This produces the untracked metrics used by Chromium's Skia font path; Skia's implementation suppresses tracking through a private descriptor attribute, which this port does not use. Other font families retain their original optical sizing and kerning.

## Evidence

- `native/scripts/capture-emoji-font.ts`: actual original Electron DOM widths plus CDP platform-font receipts, 12 sizes from 9px to 32px, ordinary/ZWJ/variation-selector/flag emoji and mixed Latin text.
- `native/crates/backchat-desktop/examples/emoji_font_metrics.rs`: actual GPUI shaping counterpart.
- Workspace `migration/emoji-font-parity.json`: 168 UI-stack/Menlo measurements differ by at most 0.015229px (less than Chromium's 1/64px layout unit); all 180 pure-emoji measurements are exact.
- Workspace `validation/check-emoji-font.py`: assertions and receipt regeneration.
- Workspace `migration/native-pre-wrap-emoji-fixed.log`: **30/30** original Unicode/JSON width cases and **8,836/8,836** original ASCII break pairs; default wrapping cache isolation also passes.
- Workspace `migration/coretext-emoji-optical.log`: public CoreText API experiment; `migration/apple-emoji-trak.bin` is the table returned by public `CTFontCopyTable`.

The 24 mixed-Latin examples with Apple Color Emoji as the *entire* CSS family are retained in the raw capture but excluded from the application-stack claim: Chromium uses its default Times fallback there, unlike GPUI. Backchat's actual UI and code stacks are covered above. This is a macOS font-system fix; it does not establish cross-platform emoji equivalence.

Primary references: [Apple CoreText optical-size attribute](https://developer.apple.com/documentation/coretext/kctfontopticalsizeattribute), [Apple tracking table specification](https://developer.apple.com/fonts/TrueType-Reference-Manual/RM06/Chap6trak.html), [Skia's exact CoreText font-copy implementation](https://github.com/google/skia/blob/adb9a67e0f81b5a8f5a30a490b539de28d163674/src/utils/mac/SkCTFontCreateExactCopy.cpp).
