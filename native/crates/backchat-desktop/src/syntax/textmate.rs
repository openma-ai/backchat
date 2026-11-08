//! Rust-owned TextMate tokenization using the exact Shiki 4.4.1 grammar/theme data.
//! See docs/FILE_SYNTAX_PARITY.md for the original V8 warm-process discrepancy.
use irosashi::{
    CodeToTokensOptions, DefaultColor, Highlighter, HighlighterBuilder, HtmlOptions, HtmlRenderer,
    Node,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, OnceLock},
};

pub const MAX_CHARS: usize = 400_000;
pub const MAX_LINES: usize = 12_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub text: String,
    pub style: BTreeMap<String, String>,
}
#[derive(Clone, Debug)]
pub struct Document {
    pub lines: Vec<Vec<Run>>,
    pub highlighted: bool,
}

/// The source JS engine deliberately keeps ASCII word boundaries while its \w is Unicode.
/// Oniguruma's W option changes only the boundary semantics. Quoted/class escapes stay literal.
fn compatible_regex(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    let mut depth = 0usize;
    let mut quoted = false;
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(n) = chars.next() {
                if n == 'Q' {
                    quoted = true;
                } else if n == 'E' {
                    quoted = false;
                }
                if depth == 0 && !quoted && (n == 'b' || n == 'B') {
                    out.push_str("(?W:");
                    out.push('\\');
                    out.push(n);
                    out.push(')');
                } else {
                    out.push(c);
                    out.push(n);
                }
            } else {
                out.push(c);
            }
        } else {
            if !quoted {
                if c == '[' {
                    depth += 1;
                } else if c == ']' {
                    depth = depth.saturating_sub(1);
                }
            }
            out.push(c);
        }
    }
    out
}
fn prepare_grammar(value: &mut Value, rejected: &Value) {
    match value {
        Value::Object(map) => {
            for (key, value) in map.iter_mut() {
                if ["match", "begin", "end", "while"].contains(&key.as_str()) {
                    if let Some(pattern) = value.as_str() {
                        *value = Value::String(if rejected.get(pattern).is_some() {
                            "(?!)".into()
                        } else {
                            compatible_regex(pattern)
                        });
                    }
                } else {
                    prepare_grammar(value, rejected);
                }
            }
        }
        Value::Array(values) => {
            for value in values {
                prepare_grammar(value, rejected);
            }
        }
        _ => {}
    }
}
struct Engine {
    highlighter: Highlighter,
    languages: std::collections::HashSet<String>,
}
fn engine() -> Result<&'static Engine, &'static str> {
    static ENGINE: OnceLock<Result<Engine, String>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            let data: Value =
                serde_json::from_slice(include_bytes!("../assets/textmate/grammars.json"))
                    .map_err(|e| e.to_string())?;
            let themes: Value =
                serde_json::from_slice(include_bytes!("../assets/textmate/themes.json"))
                    .map_err(|e| e.to_string())?;
            let compat: Value =
                serde_json::from_slice(include_bytes!("../assets/textmate/regex-compat.json"))
                    .map_err(|e| e.to_string())?;
            let mut builder = HighlighterBuilder::without_bundled_assets();
            for (name, grammar) in data["grammars"]
                .as_object()
                .ok_or("Invalid grammar catalogue")?
            {
                let mut grammar = grammar.clone();
                prepare_grammar(&mut grammar, &compat["rejected"]);
                builder = builder
                    .grammar(
                        name,
                        serde_json::to_vec(&grammar).map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?;
            }
            let mut languages = std::collections::HashSet::new();
            for info in data["languages"]
                .as_array()
                .ok_or("Invalid language catalogue")?
            {
                let name = info["id"].as_str().ok_or("Missing language id")?;
                languages.insert(name.to_owned());
                for alias in info["aliases"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    languages.insert(alias.to_owned());
                    builder = builder.alias(alias, name);
                }
            }
            builder = builder
                .theme(
                    "github-light",
                    serde_json::to_vec(&themes["light"]).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?
                .theme(
                    "github-dark",
                    serde_json::to_vec(&themes["dark"]).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?;
            Ok(Engine {
                highlighter: builder.build().map_err(|e| e.to_string())?,
                languages,
            })
        })
        .as_ref()
        .map_err(String::as_str)
}
fn plain(source: &str) -> Document {
    Document {
        highlighted: false,
        lines: source
            .strip_suffix('\n')
            .unwrap_or(source)
            .split('\n')
            .map(|text| {
                vec![Run {
                    text: text.into(),
                    style: BTreeMap::new(),
                }]
            })
            .collect(),
    }
}
fn node_text(node: &Node, out: &mut String) {
    match node {
        Node::Text(s) => out.push_str(s),
        Node::Element { children, .. } => {
            for c in children {
                node_text(c, out);
            }
        }
        _ => {}
    }
}
fn node_lines(node: &Node, lines: &mut Vec<Vec<Run>>) {
    let Node::Element {
        attrs, children, ..
    } = node
    else {
        return;
    };
    if attrs
        .iter()
        .any(|(k, v)| k == "class" && v.split_whitespace().any(|c| c == "line"))
    {
        let mut line = vec![];
        for child in children {
            let Node::Element { attrs, .. } = child else {
                continue;
            };
            let mut text = String::new();
            node_text(child, &mut text);
            let style = attrs
                .iter()
                .find(|(k, _)| k == "style")
                .map(|(_, v)| v.as_str())
                .unwrap_or("")
                .split(';')
                .filter_map(|s| s.split_once(':'))
                .map(|(k, v)| (k.trim().into(), v.trim().to_ascii_lowercase()))
                .collect();
            line.push(Run { text, style });
        }
        lines.push(line);
    } else {
        for child in children {
            node_lines(child, lines);
        }
    }
}
fn tokenize(source: &str, language: &str) -> Result<Document, String> {
    if language == "text"
        || source.encode_utf16().count() > MAX_CHARS
        || source.split('\n').count() > MAX_LINES
    {
        return Ok(plain(source));
    }
    let engine = engine().map_err(str::to_owned)?;
    if !engine.languages.contains(language) {
        return Ok(plain(source));
    }
    let mut options = CodeToTokensOptions::new(language, "");
    options.include_scopes = true;
    options.max_line_length = Some(0); // Source guards the whole file, not individual lines.
    let themes = BTreeMap::from([
        ("light".into(), "github-light".into()),
        ("dark".into(), "github-dark".into()),
    ]);
    let tokens = engine
        .highlighter
        .code_to_tokens_multi(source, &themes, &options)
        .map_err(|e| e.to_string())?;
    let mut html_options = HtmlOptions::shiki();
    html_options.default_color = DefaultColor::Off;
    // Consume a Rust tree directly. No HTML parsing, web view, JavaScript, or native JS engine.
    let tree = HtmlRenderer::new().tree(&tokens, &html_options);
    let mut lines = vec![];
    node_lines(&tree, &mut lines);
    if source.ends_with('\n') {
        lines.push(vec![]);
    }
    Ok(Document {
        lines,
        highlighted: true,
    })
}

/// Prepare off the UI thread before a file becomes ready. Both themes share one tokenization.
pub fn prepare(source: &str, language: &str) -> Arc<Document> {
    type Cache = VecDeque<(String, String, Arc<Document>)>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(VecDeque::new()));
    if let Some(doc) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(s, l, _)| s == source && l == language)
        .map(|(_, _, d)| d.clone())
    {
        return doc;
    }
    let document = Arc::new(tokenize(source, language).unwrap_or_else(|_| plain(source)));
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    cache.push_back((source.into(), language.into(), document.clone()));
    while cache.len() > 24 {
        cache.pop_front();
    }
    document
}

#[cfg(test)]
mod tests {
    use super::*;
    fn normalized(html: &str) -> Vec<Vec<Run>> {
        let doc = scraper::Html::parse_fragment(html);
        let lines = scraper::Selector::parse("span.line").unwrap();
        let spans = scraper::Selector::parse("span").unwrap();
        doc.select(&lines)
            .map(|line| {
                line.select(&spans)
                    .filter(|s| s.value().attr("class") != Some("line"))
                    .map(|s| Run {
                        text: s.text().collect(),
                        style: s
                            .value()
                            .attr("style")
                            .unwrap_or("")
                            .split(';')
                            .filter_map(|v| v.split_once(':'))
                            .map(|(k, v)| (k.trim().into(), v.trim().to_ascii_lowercase()))
                            .collect(),
                    })
                    .collect()
            })
            .collect()
    }
    #[test]
    fn original_shiki_tokens_and_dual_themes() {
        let warm: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/fixtures/shiki-original.json")).unwrap();
        let cold: Vec<Value> = serde_json::from_str(include_str!(
            "../../tests/fixtures/shiki-cold-original.json"
        ))
        .unwrap();
        let mut warm_discrepancies = vec![];
        for c in &warm {
            let lang = c["language"].as_str().unwrap();
            let source = c["source"].as_str().unwrap();
            let result = tokenize(source, lang).unwrap();
            if let Some(html) = c["html"].as_str() {
                if result.lines != normalized(html) {
                    warm_discrepancies.push(lang);
                }
            } else {
                assert!(!result.highlighted, "{lang}");
            }
        }
        // Preserve the original warmed V8 defect in the evidence; do not silently discard it.
        assert_eq!(warm_discrepancies, ["bsl", "cmake", "vb"]);
        for c in cold {
            let lang = c["language"].as_str().unwrap();
            assert_eq!(
                tokenize(c["source"].as_str().unwrap(), lang).unwrap().lines,
                normalized(c["html"].as_str().unwrap()),
                "fresh original {lang}"
            );
        }
    }
    #[test]
    fn original_plain_fallback_limits_and_line_endings() {
        for (source, expected) in [("", 1), ("a\n", 1), ("a\n\n", 2), ("a\r\n", 1)] {
            let d = prepare(source, "text");
            assert!(!d.highlighted);
            assert_eq!(d.lines.len(), expected);
        }
        assert_eq!(prepare("a\r\n", "text").lines[0][0].text, "a\r");
        assert!(!prepare(&"🚀".repeat(200_001), "typescript").highlighted);
        assert!(!prepare(&"a\n".repeat(12_000), "typescript").highlighted);
        assert!(!prepare("const x=1", "not-a-language").highlighted);
        let d = prepare("const x=1;\n", "typescript");
        assert!(d.highlighted);
        assert_eq!(d.lines.len(), 2);
    }
    #[test]
    fn boundary_rewrite_keeps_classes_quotes_and_escaped_slashes() {
        assert_eq!(compatible_regex(r"\bword\B"), r"(?W:\b)word(?W:\B)");
        assert_eq!(compatible_regex(r"[\b]\Q\b\E\\b"), r"[\b]\Q\b\E\\b");
    }
}
