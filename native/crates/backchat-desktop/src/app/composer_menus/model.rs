//! cmdk 1.1.1 command-score and source grouped-command-menu-search.ts ranking.
//! The original command-score implementation is MIT licensed (Timothy O'Brien).
use serde_json::Value;
use std::collections::HashMap;
fn separator(c: u16) -> bool {
    b"\\/_+.#\"@[({&".contains(&(c as u8)) && c < 128
}
fn space(c: u16) -> bool {
    c == b'-' as u16 || char::from_u32(c as u32).is_some_and(char::is_whitespace)
}
fn normalized(s: &str) -> Vec<u16> {
    s.to_lowercase()
        .encode_utf16()
        .map(|c| if space(c) { 32 } else { c })
        .collect()
}
pub(super) fn command_score(value: &str, query: &str) -> f64 {
    fn recurse(
        raw: &[u16],
        query: &[u16],
        text: &[u16],
        needle: &[u16],
        start: usize,
        index: usize,
        memo: &mut HashMap<(usize, usize), f64>,
    ) -> f64 {
        if index == query.len() {
            return if start == raw.len() { 1. } else { 0.99 };
        }
        if let Some(score) = memo.get(&(start, index)) {
            return *score;
        }
        let Some(&character) = needle.get(index) else {
            return 0.;
        };
        let mut best = 0.;
        for position in start..text.len() {
            if text[position] != character {
                continue;
            }
            let mut score = recurse(raw, query, text, needle, position + 1, index + 1, memo);
            if score > best {
                if position == start {
                } else if position > 0 && raw.get(position - 1).copied().is_some_and(separator) {
                    score *= 0.8;
                    if start > 0 {
                        score *= 0.999_f64.powi(
                            raw[start.min(raw.len())..(position - 1).min(raw.len())]
                                .iter()
                                .filter(|c| separator(**c))
                                .count() as i32,
                        );
                    }
                } else if position > 0 && raw.get(position - 1).copied().is_some_and(space) {
                    score *= 0.9;
                    if start > 0 {
                        score *= 0.999_f64.powi(
                            raw[start.min(raw.len())..(position - 1).min(raw.len())]
                                .iter()
                                .filter(|c| space(**c))
                                .count() as i32,
                        );
                    }
                } else {
                    score *= 0.17;
                    if start > 0 {
                        score *= 0.999_f64.powi((position - start) as i32);
                    }
                }
                if raw.get(position) != query.get(index) {
                    score *= 0.9999;
                }
            }
            let previous = position.checked_sub(1).and_then(|p| text.get(p));
            if (score < 0.1 && previous == needle.get(index + 1))
                || (needle.get(index + 1) == needle.get(index) && previous != needle.get(index))
            {
                let transposed =
                    recurse(raw, query, text, needle, position + 1, index + 2, memo) * 0.1;
                if transposed > score {
                    score = transposed;
                }
            }
            if score > best {
                best = score;
            }
        }
        memo.insert((start, index), best);
        best
    }
    recurse(
        &value.encode_utf16().collect::<Vec<_>>(),
        &query.encode_utf16().collect::<Vec<_>>(),
        &normalized(value),
        &normalized(query),
        0,
        0,
        &mut HashMap::new(),
    )
}
pub(super) fn item_score(value: &str, keywords: &[String], query: &str) -> f64 {
    let query = query.trim();
    if query.is_empty() {
        return 1.;
    }
    std::iter::once(value)
        .chain(keywords.iter().map(String::as_str))
        .map(|text| command_score(text, query))
        .fold(0., f64::max)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn original_cmdk_score_and_group_search_oracle() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../../fixtures/composer-menu-search.json"
        ))
        .unwrap();
        for row in fixture["scores"].as_array().unwrap() {
            let actual = command_score(row[0].as_str().unwrap(), row[1].as_str().unwrap());
            let expected = row[2].as_f64().unwrap();
            assert!(
                (actual - expected).abs() < 1e-12,
                "{row}: {actual} != {expected}"
            );
        }
        for case in fixture["groups"].as_array().unwrap() {
            let query = case["query"].as_str().unwrap();
            let mut actual = vec![];
            for group in case["input"].as_array().unwrap() {
                let mut rows = group["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .enumerate()
                    .filter_map(|(i, item)| {
                        let keywords = item["keywords"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect::<Vec<_>>();
                        let score = item_score(item["value"].as_str().unwrap(), &keywords, query);
                        (score > 0.).then_some((i, score, item))
                    })
                    .collect::<Vec<_>>();
                if rows.is_empty() {
                    continue;
                }
                if !query.trim().is_empty() {
                    rows.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
                }
                let mut out = group.clone();
                out["items"] =
                    serde_json::json!(rows.into_iter().map(|(_, _, v)| v).collect::<Vec<_>>());
                actual.push(out);
            }
            assert_eq!(
                serde_json::json!(actual),
                case["expected"],
                "query {query:?}"
            );
        }
    }
}
