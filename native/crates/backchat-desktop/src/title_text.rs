//! Source renderer/lib/markdown-plain-text.ts, including ECMAScript boundaries.
//! Display-only normalization: persisted labels and rename input remain raw.
use regress::Regex;
use std::sync::LazyLock;
static RULES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"^[ \t]*(`{3,}|~{3,})[^\n]*$", "m", ""),
        (r"^[ \t]{0,3}([-*_])([ \t]*\1){2,}[ \t]*$", "m", ""),
        (r"^[ \t]{0,3}#{1,6}[ \t]+", "m", ""),
        (r"^[ \t]{0,3}>[ \t]?", "m", ""),
        (r"^[ \t]*[-*+][ \t]+", "m", ""),
        (r"^[ \t]*\d+[.)][ \t]+", "m", ""),
        (r"`+([^`]*)`+", "", "$1"),
        (r"!?\[([^\]]*)\]\([^)]*\)", "", "$1"),
        (r"\[([^\]]+)\]\[[^\]]*\]", "", "$1"),
        (r"<((?:https?|mailto):[^>\s]+)>", "", "$1"),
        (r"\*\*\*([^*]+)\*\*\*", "", "$1"),
        (r"\*\*([^*]+)\*\*", "", "$1"),
        (r"(^|[^\w*])\*([^*\s][^*]*?)\*(?![\w*])", "", "$1$2"),
        (r"(^|[^\w_])__([^_]+)__(?![\w_])", "", "$1$2"),
        (r"(^|[^\w_])_([^_\s][^_]*?)_(?![\w_])", "", "$1$2"),
        (r"~~([^~]+)~~", "", "$1"),
    ]
    .into_iter()
    .map(|(pattern, flags, replacement)| {
        (
            Regex::with_flags(pattern, flags).expect("source title regex"),
            replacement,
        )
    })
    .collect()
});
static HTML: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"</?[a-zA-Z][^>]*>").unwrap());
static ANGLES: LazyLock<Regex> = LazyLock::new(|| Regex::new("[<>]").unwrap());
static SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
static TRIM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s+|\s+$").unwrap());
pub fn plain(markdown: &str) -> String {
    if markdown.is_empty() {
        return String::new();
    }
    let mut text = markdown.to_owned();
    for (re, replacement) in RULES.iter() {
        text = re.replace_all(&text, replacement);
    }
    loop {
        let next = HTML.replace_all(&text, "");
        if next == text {
            break;
        }
        text = next;
    }
    text = SPACE.replace_all(&ANGLES.replace_all(&text, ""), " ");
    text = TRIM.replace_all(&text, "");
    if text.is_empty() {
        ANGLES.replace_all(&TRIM.replace_all(markdown, ""), "")
    } else {
        text
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn original_title_normalization_cases() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../../fixtures/title-text.json")).unwrap();
        for case in &cases {
            assert_eq!(
                super::plain(case["input"].as_str().unwrap()),
                case["expected"].as_str().unwrap(),
                "input {:?}",
                case["input"]
            );
        }
        assert!(cases.len() > 3000);
    }
}
