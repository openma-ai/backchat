# Native file syntax highlighting

The file viewer now uses Rust TextMate parsing and native GPUI glyph runs. It does not execute Shiki JavaScript, launch a tokenizer web view, or use the old approximate Syntect grammars. Chat Markdown fences remain plain, matching the actual original chat renderer.

## Fixed inputs and implementation

- Original installed Shiki 4.4.1: 242 language identities and aliases, 260 referenced grammar definitions, GitHub light/dark theme JSON.
- Rust engine: irosashi 0.3.0 / Ferroni 1.10.0, fixed in Cargo.lock; the small irosashi source fork and MIT license are in vendor/irosashi. Later equal-specificity theme properties must override earlier properties, as in original vscode-textmate; this is the fork's only engine modification.
- Adapter preserves the original JavaScript engine's ASCII word boundaries independently of Unicode `\\w`. The one original rejected regex is captured and becomes a never-match pattern under the original forgiving policy.
- Both themes are tokenized together on the existing file-load worker before its ready message. A bounded 24-document cache avoids repeat tokenization on render/theme switch.
- Generated Rust tree nodes become GPUI text runs directly. No HTML or JavaScript renderer is used.
- Original limits: 400,000 UTF-16 code units and 12,000 newline-separated lines. Unknown/plain/failure cases use plain text. Plain text drops one final newline; highlighted output keeps the final empty line.
- Actual original CSS/CDP confirms Menlo-Regular 12px, weight400, 20px line height; padding10px top/16px bottom, 14px on each side of the measured digit gutter. Source theme font-weight/style variables are emitted but its CSS binds only foreground colors, so the native renderer does likewise.

## Evidence and the original V8 defect

`tests/fixtures/shiki-original.json` records 255 calls through the unmodified original highlightCode function in actual Electron. All token texts, run boundaries, and both theme variable maps are compared. The original warmed process disagrees with Rust in BSL, CMake, and VB. Fresh actual Electron processes running those identical three inputs produce different original output; all three fresh outputs match Rust. Both records are preserved, not replaced or silently skipped.

This behavior matches the upstream V8 regular-expression modifier defect documented at https://github.com/nodejs/node/issues/66277. The issue's later bisect identifies several modifier fixes; the cumulative-code-limit trigger is described there separately from the full refactor. The source's result depends on prior unrelated regex compilation and therefore is not a deterministic language rule to transplant. Rust does not deliberately reproduce that V8 defect. This remains an explicit observable difference from a sufficiently warmed original process, not a claim of universal byte-equivalence.

Original captures:

- migration/original-shiki-manifest.json and shiki-electron-engine.json: pinned versions/counts and actual renderer identity.
- migration/shiki-scanner-trace.json: original regex calls, indexes, native flags, fresh-copy and simplified-pattern comparisons.
- migration/shiki-electron-cold.json / tests/fixtures/shiki-cold-original.json: three fresh-process outputs.
- migration/original-file-code-style.json: actual light/dark computed typography, token colors, and CDP platform font.
- migration/textmate-native-tests.log: focused native oracle/line-limit/escape tests.

## Scope of the evidence

The 255 scenarios include all 242 language IDs, realistic multiline/embedded-language samples for common languages, source files, CRLF, tabs, empty input, incomplete syntax, Unicode, and trailing blank lines. A short generic sample for a language does not prove its entire grammar. Full arbitrary TextMate regex equivalence, non-Mac font rendering, and original warmed-V8 failure reproduction are not claimed. Native screenshot and interaction receipts are recorded separately from these token tests.


## Native rendering receipt

`validation/native-file-syntax-receipt.json` records a real Metal/GPUI fixture using the production file renderer, light/dark capture, and horizontal offset −250px. The process exits successfully after all three phases. `native-file-syntax-geometry.json` compares native shaped caret positions with actual Electron DOM ranges: maximum difference 0.0391px across this fixture, and the first glyph following a tab agrees exactly at57.796875px. Tabs use four native zero-glyph advances and include the source inline gutter in their stop origin, preserving original tab bytes. The sticky gutter remains at its viewport column while text scrolls beneath it. Both native and original PNGs are in validation/.

The native pixel fixture covers layout/color rendering and scroll geometry; it is separate from a complete file-browser user journey. File selection accessibility/copy and non-Mac render parity still require dedicated validation. No old delivery artifact was modified.
