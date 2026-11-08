//! Native port of remend 1.3.0's default pipeline (Apache-2.0, see licenses/remend-1.3.0-APACHE-2.0.txt).
//! The original Streamdown entry applies this to settled and streaming text alike.
use regex::Regex;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};
fn re(pattern: &'static str) -> Arc<Regex> {
    static CACHE: OnceLock<Mutex<HashMap<&'static str, Arc<Regex>>>> = OnceLock::new();
    CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .entry(pattern)
        .or_insert_with(|| Arc::new(Regex::new(pattern).expect("constant remend expression")))
        .clone()
}
fn ch(s: &str, i: usize) -> char {
    s.get(i..).and_then(|s| s.chars().next()).unwrap_or('\0')
}
fn prev(s: &str, i: usize) -> char {
    s.get(..i)
        .and_then(|s| s.chars().next_back())
        .unwrap_or('\0')
}
fn word(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}
fn empty_content(s: &str) -> bool {
    s.chars().all(|c| c.is_whitespace() || "_~*`".contains(c))
}
fn triple_at(s: &str, i: usize) -> bool {
    s.as_bytes().get(i..i + 3) == Some(b"```")
}
fn part_of_fence(s: &str, i: usize) -> bool {
    triple_at(s, i) || (i >= 1 && triple_at(s, i - 1)) || (i >= 2 && triple_at(s, i - 2))
}
fn code_at(s: &str, position: usize) -> bool {
    let b = s.as_bytes();
    let (mut inline, mut fence, mut i) = (false, false, 0);
    while i < position && i < b.len() {
        if b[i] == b'\\' && b.get(i + 1) == Some(&b'`') {
            i += 2;
            continue;
        }
        if triple_at(s, i) {
            fence = !fence;
            i += 3;
            continue;
        }
        if !fence && b[i] == b'`' {
            inline = !inline
        }
        i += 1
    }
    inline || fence
}
fn closed_code_at(s: &str, position: usize) -> bool {
    let b = s.as_bytes();
    let (mut inline, mut fence, mut start, mut i) = (false, false, 0, 0);
    while i < b.len() {
        if b[i] == b'\\' && b.get(i + 1) == Some(&b'`') {
            i += 2;
            continue;
        }
        if triple_at(s, i) {
            fence = !fence;
            i += 3;
            continue;
        }
        if !fence && b[i] == b'`' {
            if inline {
                if start < position && position < i {
                    return true;
                }
                inline = false
            } else {
                inline = true;
                start = i
            }
        }
        i += 1
    }
    false
}
fn math_at(s: &str, p: usize) -> bool {
    let b = s.as_bytes();
    let (mut single, mut double, mut i) = (false, false, 0);
    while i < p && i < b.len() {
        if b[i] == b'\\' && b.get(i + 1) == Some(&b'$') {
            i += 2;
            continue;
        }
        if b[i] == b'$' {
            if b.get(i + 1) == Some(&b'$') {
                double = !double;
                single = false;
                i += 1
            } else if !double {
                single = !single
            }
        }
        i += 1
    }
    single || double
}
fn in_url(s: &str, p: usize) -> bool {
    for i in (0..p).rev() {
        match s.as_bytes()[i] {
            b')' | b'\n' => return false,
            b'(' => {
                return i > 0
                    && s.as_bytes()[i - 1] == b']'
                    && s[p..].split('\n').next().unwrap_or("").contains(')');
            }
            _ => {}
        }
    }
    false
}
fn in_tag(s: &str, p: usize) -> bool {
    for i in (0..p).rev() {
        match s.as_bytes()[i] {
            b'>' | b'\n' => return false,
            b'<' => return ch(s, i + 1).is_ascii_alphabetic() || ch(s, i + 1) == '/',
            _ => {}
        }
    }
    false
}
fn line_rule(s: &str, p: usize, marker: char) -> bool {
    let start = s[..p].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let end = s[p..].find('\n').map(|i| p + i).unwrap_or(s.len());
    let line = &s[start..end];
    line.chars().filter(|c| *c == marker).count() >= 3
        && line.chars().all(|c| c == marker || c == ' ' || c == '\t')
}
fn count_pairs(s: &str, marker: u8) -> usize {
    let b = s.as_bytes();
    let (mut count, mut fence, mut i) = (0, false, 0);
    while i < b.len() {
        if triple_at(s, i) {
            fence = !fence;
            i += 3;
            continue;
        }
        if !fence && b[i] == marker && b.get(i + 1) == Some(&marker) {
            count += 1;
            i += 1
        }
        i += 1
    }
    count
}
fn count_triples(s: &str) -> usize {
    let b = s.as_bytes();
    let (mut count, mut n, mut fence, mut i) = (0, 0, false, 0);
    while i < b.len() {
        if triple_at(s, i) {
            count += n / 3;
            n = 0;
            fence = !fence;
            i += 3;
            continue;
        }
        if !fence {
            if b[i] == b'*' {
                n += 1
            } else {
                count += n / 3;
                n = 0
            }
        }
        i += 1
    }
    count + n / 3
}
fn skip_star(s: &str, i: usize) -> bool {
    let a = prev(s, i);
    let b = ch(s, i + 1);
    if a == '\\' || math_at(s, i) {
        return true;
    }
    if a != '*' && b == '*' {
        return ch(s, i + 2) != '*';
    }
    a == '*'
        || (word(a) && word(b))
        || ((a == '\0' || matches!(a, ' ' | '\t' | '\n'))
            && (b == '\0' || matches!(b, ' ' | '\t' | '\n')))
}
fn skip_under(s: &str, i: usize) -> bool {
    let a = prev(s, i);
    let b = ch(s, i + 1);
    a == '\\'
        || math_at(s, i)
        || in_url(s, i)
        || in_tag(s, i)
        || a == '_'
        || b == '_'
        || (word(a) && word(b))
}
fn count_single(s: &str, marker: u8) -> usize {
    let b = s.as_bytes();
    let (mut count, mut fence, mut i) = (0, false, 0);
    while i < b.len() {
        if triple_at(s, i) {
            fence = !fence;
            i += 3;
            continue;
        }
        if !fence
            && b[i] == marker
            && !(if marker == b'*' {
                skip_star(s, i)
            } else {
                skip_under(s, i)
            })
        {
            count += 1
        }
        i += 1
    }
    count
}
fn first_single(s: &str, marker: u8) -> Option<usize> {
    let b = s.as_bytes();
    let (mut fence, mut i) = (false, 0);
    while i < b.len() {
        if triple_at(s, i) {
            fence = !fence;
            i += 3;
            continue;
        }
        if !fence
            && b[i] == marker
            && prev(s, i) != marker as char
            && ch(s, i + 1) != marker as char
            && prev(s, i) != '\\'
            && !math_at(s, i)
            && !(marker == b'_' && in_url(s, i))
        {
            let a = prev(s, i);
            let b = ch(s, i + 1);
            if !(word(a) && word(b))
                && !(marker == b'*'
                    && (a == '\0' || matches!(a, ' ' | '\t' | '\n'))
                    && (b == '\0' || matches!(b, ' ' | '\t' | '\n')))
            {
                return Some(i);
            }
        }
        i += 1
    }
    None
}
fn invalid_emphasis(s: &str, tail: &str, at: usize, marker: char, list: bool) -> bool {
    if tail.is_empty()
        || empty_content(tail)
        || code_at(s, at)
        || closed_code_at(s, at)
        || line_rule(s, at, marker)
    {
        return true;
    }
    if list && tail.contains('\n') {
        let start = s[..at].rfind('\n').map(|i| i + 1).unwrap_or(0);
        if re(r"^\s*[-*+]\s+$").is_match(&s[start..at]) {
            return true;
        }
    }
    false
}
fn bold(s: String, marker: char) -> String {
    let pattern = if marker == '*' {
        r"(\*\*)([^*]*\*?)$"
    } else {
        r"(__)([^_]*?)$"
    };
    if let Some(c) = re(pattern).captures(&s) {
        let tail = &c[2];
        let at = s.rfind(&c[1]).unwrap();
        if !invalid_emphasis(&s, tail, at, marker, true) && count_pairs(&s, marker as u8) % 2 == 1 {
            let suffix = if marker == '*' && tail.ends_with('*') {
                "*"
            } else if marker == '*' {
                "**"
            } else {
                "__"
            };
            return s + suffix;
        }
    } else if marker == '_' {
        if let Some(c) = re(r"(__)([^_]+)_$").captures(&s) {
            let at = s.rfind(&c[1]).unwrap();
            if !code_at(&s, at) && !closed_code_at(&s, at) && count_pairs(&s, b'_') % 2 == 1 {
                return s + "_";
            }
        }
    }
    s
}
fn bold_italic(s: String) -> String {
    if re(r"^\*{4,}$").is_match(&s) {
        return s;
    }
    if let Some(c) = re(r"(\*\*\*)([^*]*?)$").captures(&s) {
        let at = s.rfind(&c[1]).unwrap();
        if !invalid_emphasis(&s, &c[2], at, '*', false)
            && count_triples(&s) % 2 == 1
            && !(count_pairs(&s, b'*') % 2 == 0 && count_single(&s, b'*') % 2 == 0)
        {
            return s + "***";
        }
    }
    s
}
fn italic(s: String, marker: char) -> String {
    let pattern = if marker == '*' {
        r"(\*)([^*]*?)$"
    } else {
        r"(_)([^_]*?)$"
    };
    if !re(pattern).is_match(&s) {
        return s;
    }
    let Some(at) = first_single(&s, marker as u8) else {
        return s;
    };
    let tail = &s[at + 1..];
    if tail.is_empty()
        || empty_content(tail)
        || code_at(&s, at)
        || closed_code_at(&s, at)
        || count_single(&s, marker as u8) % 2 == 0
    {
        return s;
    }
    if marker == '*' {
        return s + "*";
    }
    if let Some(head) = s.strip_suffix("**") {
        if count_pairs(head, b'*') % 2 == 1 {
            if let (Some(bold), Some(italic)) = (head.find("**"), first_single(head, b'_')) {
                if bold < italic {
                    return format!("{head}_**");
                }
            }
        }
    }
    let head = s.trim_end_matches('\n');
    format!("{head}_{}", &s[head.len()..])
}
fn inline_code(s: String) -> String {
    if re(r"^```[^`\n]*```?$").is_match(&s) && !s.contains('\n') {
        return if s.ends_with("``") && !s.ends_with("```") {
            s + "`"
        } else {
            s
        };
    }
    if s.matches("```").count() % 2 == 1 {
        return s;
    }
    if let Some(c) = re(r"(`)([^`]*?)$").captures(&s) {
        if c[2].is_empty() || empty_content(&c[2]) {
            return s;
        }
        let (mut count, mut i) = (0, 0);
        while i < s.len() {
            if s.as_bytes()[i] == b'\\' && s.as_bytes().get(i + 1) == Some(&b'`') {
                i += 2;
                continue;
            }
            if s.as_bytes()[i] == b'`' && !part_of_fence(&s, i) {
                count += 1
            }
            i += 1
        }
        if count % 2 == 1 {
            return s + "`";
        }
    }
    s
}
fn strike(s: String) -> String {
    if let Some(c) = re(r"(~~)([^~]*?)$").captures(&s) {
        if c[2].is_empty() || empty_content(&c[2]) {
            return s;
        }
        let at = s.rfind(&c[1]).unwrap();
        if !code_at(&s, at) && !closed_code_at(&s, at) && s.matches("~~").count() % 2 == 1 {
            return s + "~~";
        }
    } else if let Some(c) = re(r"(~~)([^~]+)~$").captures(&s) {
        let at = s.rfind(&c[1]).unwrap();
        if !code_at(&s, at) && !closed_code_at(&s, at) && s.matches("~~").count() % 2 == 1 {
            return s + "~";
        }
    }
    s
}
fn matching_open(s: &str, close: usize) -> Option<usize> {
    let mut depth = 1;
    for i in (0..close).rev() {
        match s.as_bytes()[i] {
            b']' => depth += 1,
            b'[' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}
fn matching_close(s: &str, open: usize) -> Option<usize> {
    let mut depth = 1;
    for i in open + 1..s.len() {
        match s.as_bytes()[i] {
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}
fn links(s: String) -> String {
    if let Some(close) = s.rfind("](") {
        if !code_at(&s, close) && !s[close + 2..].contains(')') {
            if let Some(open) = matching_open(&s, close) {
                if !code_at(&s, open) {
                    if open > 0 && s.as_bytes()[open - 1] == b'!' {
                        return s[..open - 1].to_string();
                    }
                    return format!(
                        "{}[{}](streamdown:incomplete-link)",
                        &s[..open],
                        &s[open + 1..close]
                    );
                }
            }
        }
    }
    for (open, c) in s.char_indices().rev() {
        if c == '['
            && !code_at(&s, open)
            && (!s[open + 1..].contains(']') || matching_close(&s, open).is_none())
        {
            if open > 0 && s.as_bytes()[open - 1] == b'!' {
                return s[..open - 1].to_string();
            }
            return s + "](streamdown:incomplete-link)";
        }
    }
    s
}
fn single_tilde(s: String) -> String {
    let mut out = String::new();
    let mut offset = 0;
    for (i, c) in s.char_indices() {
        if c == '~' && word(prev(&s, i)) && word(ch(&s, i + 1)) && !code_at(&s, i) {
            out.push_str(&s[offset..i]);
            out.push_str("\\~");
            offset = i + 1
        }
    }
    out.push_str(&s[offset..]);
    out
}
fn comparison(s: String) -> String {
    let pattern = re(r"(?m)^(\s*(?:[-*+]|\d+[.)]) +)>(=?\s*[$]?\d)");
    let mut out = String::new();
    let mut offset = 0;
    for caps in pattern.captures_iter(&s) {
        let m = caps.get(0).unwrap();
        if code_at(&s, m.start()) {
            continue;
        }
        out.push_str(&s[offset..m.start()]);
        out.push_str(&caps[1]);
        out.push_str("\\>");
        out.push_str(&caps[2]);
        offset = m.end()
    }
    out.push_str(&s[offset..]);
    out
}
fn html_tags(s: String) -> String {
    if let Some(m) = re(r"<[a-zA-Z/][^>]*$").find(&s) {
        if !code_at(&s, m.start()) {
            return s[..m.start()].trim_end().to_string();
        }
    }
    s
}
fn setext(s: String) -> String {
    let Some(i) = s.rfind('\n') else { return s };
    let last = &s[i + 1..];
    let trimmed = last.trim();
    if matches!(trimmed, "-" | "--" | "=" | "==")
        && !re(r"^\s*[-=]{1,2}\s+$").is_match(last)
        && s[..i]
            .split('\n')
            .next_back()
            .is_some_and(|s| !s.trim().is_empty())
    {
        return s + "\u{200b}";
    }
    s
}
fn math(s: String) -> String {
    let b = s.as_bytes();
    let (mut count, mut inline, mut i) = (0, false, 0);
    while i + 1 < b.len() {
        if b[i] == b'`' && !part_of_fence(&s, i) {
            inline = !inline
        }
        if !inline && b[i] == b'$' && b[i + 1] == b'$' {
            count += 1;
            i += 1
        }
        i += 1
    }
    if count % 2 == 0 {
        return s;
    }
    if s.ends_with('$') && !s.ends_with("$$") {
        return s + "$";
    }
    if s.find("$$").is_some_and(|i| s[i..].contains('\n')) && !s.ends_with('\n') {
        return s + "\n$$";
    }
    s + "$$"
}
pub(super) fn complete(source: &str) -> String {
    let s = if source.ends_with(' ') && !source.ends_with("  ") {
        source[..source.len() - 1].to_string()
    } else {
        source.to_string()
    };
    let s = links(setext(html_tags(comparison(single_tilde(s)))));
    if s.ends_with("](streamdown:incomplete-link)") {
        return s;
    }
    math(strike(inline_code(italic(
        italic(bold(bold(bold_italic(s), '*'), '_'), '*'),
        '_',
    ))))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn all_original_streaming_prefixes_match() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../tests/fixtures/remend-original.json"))
                .unwrap();
        for c in cases {
            assert_eq!(
                complete(c["input"].as_str().unwrap()),
                c["output"].as_str().unwrap(),
                "input {:?}",
                c["input"]
            );
        }
    }
}
