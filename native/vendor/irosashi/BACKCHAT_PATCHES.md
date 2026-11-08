# Backchat TextMate integration

Pinned upstream crate irosashi 0.3.0, Git commit 51322fa8606e36250d023421a158f388756711ff. MIT license is retained in LICENSE. Default bundled assets are disabled; Backchat supplies its original Shiki 4.4.1 grammar and theme JSON.

One local engine correction: theme/matcher.rs lets later equal-specificity properties override earlier rules. This matches the original vscode-textmate rule insertion behavior; the original GitHub regex-escape theme has duplicated equal-scope rules and exposes the defect. No fixture-specific language/color overrides.

Backchat's adapter separately applies the source JS engine's ASCII word-boundary policy without changing Unicode \\w, and replaces exactly the one regex which its forgiving engine rejects with a never-match pattern. These policies were captured from the pinned source engine, not inferred from output samples.
