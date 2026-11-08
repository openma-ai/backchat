# Native Markdown, selection and conversation timeline

This is a verified subset of the full migration, not a claim of full UI equivalence. Original sources remain the behavior authority. The prior release checkpoint was not changed for this work.

## Implemented and compared

- Settled Markdown uses a Rust port of the installed remend 1.3.0 default pipeline, before native GFM/HTML5 parsing. 2,803 original completion/prefix fixtures pass. Apache-2.0 attribution is in `licenses/remend-1.3.0-APACHE-2.0.txt`.
- Live Markdown uses a separate Rust port of streaming-markdown 0.2.15. It retains incremental token state and the original plain held-character rule; it does not substitute settled remend output. 3,314 token-tree snapshots and 2,234 actual Chromium DOM snapshots pass, including alternate chunk sizes, Unicode and punctuation fuzz. MIT attribution is in `licenses/streaming-markdown-MIT.txt`.
- Native inline code has measured 13px Menlo, original padding/background/radius, independently shaped font sizes and baseline offsets. GPUI glyph layout, wrapping, painting and selection share the same advances. HTML5 presentation nodes, footnote ordering/backreferences, nested lists and code, table alignment and native details disclosure are implemented.
- Logical selection survives offscreen turn placeholders. Document order uses stable turn rank plus local block order; history prepending resolves anchors by matching both block identity and text. UTF-8/grapheme movement, original first-key extension after mouse selection, drag autoscroll, and same-session cross-turn copy are exercised.
- Actual AppKit accessibility exposes readable native text labels and links, with paragraph/heading/list/code/cell semantics. Text runs retain grapheme lengths and painted character positions. A real `setAccessibilitySelectedTextRange:` call selected Chinese plus a surrogate-pair emoji in the same response-selection state.
- Original three-path startup mark and three-dot animation curves match 42 actual original CSS samples; reduced-motion behavior has focused tests.
- Main-only ConversationTimeline matches the original five-prompt threshold, tick spacing, 40% viewport active line, 200ms delayed close, 288px hover panel, and separate short/virtual-long turn-jump behavior. Real native pointer interactions and original Electron measurements agree.

- Markdown links now preserve separate live and settled favicon behavior, local-file chips, fragment underlines, and the original three-action context menu. Native keyboard navigation/typeahead and clipboard results were checked against Electron. A real same-frame mouse click opens local file preview.
- Settled thoughts use their original 13/24 muted typography and block rhythm, while live thoughts retain 14/21 foreground styling. Actual source/native paragraph, heading, list, code and table coordinates agree for the mixed-content fixture. Original settled chat code in six languages is plain text in this installed version.

## Reproducible evidence

Run `cargo test -p backchat-desktop --example streaming_oracle` for incremental parser/DOM fixtures. Run the desktop test filters `markdown::`, `selection::`, `startup_loader::`, and `conversation_timeline::` for their focused contracts. Fixtures are in `crates/backchat-desktop/tests/fixtures`. The capture scripts in `native/scripts` import the actual installed original packages and create isolated Electron homes.

Task-workspace receipts (outside the shipped source tree) include:

- `migration/original-markdown-edges.json`, `original-selection-mouse-directed.json`, `original-timeline.json`
- `migration/native-inline-metrics.jsonl` (actual GPUI mixed-font metrics and selected-code width stability)
- `validation/native-markdown-selection-receipt.json`, `native-selection-drag-receipt.json`, `native-markdown-table-selection.json`, `native-markdown-details-refined.json`
- `validation/native-streaming-markdown-receipt.json` (real ACP process, six paused prefixes and completion); `native-markdown-ax-selection.jsonl` (actual NSAccessibility setter, not direct state injection)
- `validation/native-timeline-receipt.json`, `native-timeline-20.png`, and original timeline screenshots

Additional receipts: `migration/original-markdown-links.json`, `validation/native-markdown-links-receipt.json`, `native-markdown-file-fast-click.jsonl`, `native-markdown-file-link.png`, `migration/original-markdown-thought-code.json`, `validation/native-thought-style-snapshot.json`, and `native-thought-style.png`.

These are source-oracle, native-layout and actual-GUI receipts respectively; compilation alone is not marked as UI parity.

## Remaining differences and verification limits

- Full browser document Select All semantics include user prompts/footer and never-rendered virtual text; native response selection currently covers registered response blocks.
- Local-file chip hover wash/tooltip, context-menu edge collision and focus restoration still need exact original comparison. Raw HTML sanitization/protocol corners and annotation Range whitespace need further cases.
- File previews now use the pinned Rust TextMate renderer with original grammar/theme data; see FILE_SYNTAX_PARITY.md for recorded equality and original warm-cache defects. Full arbitrary grammar/token equivalence is not established. Chat fences remain original plain text.
- Native table sizing measures real shaped text but does not implement the complete CSS auto-table min-content/wrapping algorithm.
- Hover timeline backdrop blur, CSS transition interpolation and Chromium's exact smooth-scroll timing curve are not duplicated, although the final target and tested interactions match.
- Per-run font shaping/paint validation was performed on macOS. Linux and Windows per-run font parity is not established.
- The actual native paragraph/link text selection path has passed focused checks. The full application accessibility tree, document-wide selection across never-rendered blocks, and complete table/list ancestor relationships are not claimed equivalent.


File-preview syntax follow-up: see [FILE_SYNTAX_PARITY.md](FILE_SYNTAX_PARITY.md). Syntect has been replaced by a Rust TextMate engine with the original pinned grammar/theme data and explicit cold/warm original V8 evidence; this does not change the original plain chat code fences.
