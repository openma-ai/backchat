//! Renderer-side fork/child identity contracts from fork-point.ts and subagent-avatar.ts.
use crate::acp::ForkPoint;
use serde_json::Value;
use std::collections::HashMap;

pub fn nested_assistant_update(u: &Value) -> bool {
    [
        u.get("parentToolUseId"),
        u.pointer("/_meta/claudeCode/parentToolUseId"),
    ]
    .into_iter()
    .flatten()
    .any(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()))
        || ["/_meta/codex/subagent", "/_meta/codex/collaboration"]
            .iter()
            .any(|p| u.pointer(p).is_some_and(|v| !v.is_null()))
}
fn merged(turn: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    for event in turn["events"].as_array().into_iter().flatten() {
        let v = event.get("payload").unwrap_or(event);
        let u = v.get("update").unwrap_or(v);
        if nested_assistant_update(u)
            || u["sessionUpdate"] != "agent_message_chunk"
            || u["content"]["type"] != "text"
        {
            continue;
        }
        let Some(text) = u["content"]["text"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(raw) = u["messageId"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let id = raw
            .rsplit_once(":segment:")
            .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .map(|(id, _)| id)
            .unwrap_or(raw);
        if let Some((_, old)) = out.iter_mut().find(|(k, _)| k == id) {
            old.push_str(text)
        } else {
            out.push((id.into(), text.into()))
        }
    }
    out
}
pub fn fork_points(turns: &[Value]) -> HashMap<String, ForkPoint> {
    let mut complete = turns
        .iter()
        .enumerate()
        .filter(|(_, t)| t["status"] == "complete")
        .collect::<Vec<_>>();
    complete.sort_by(|(a, x), (b, y)| {
        x["startedAt"]
            .as_f64()
            .unwrap_or(0.)
            .partial_cmp(&y["startedAt"].as_f64().unwrap_or(0.))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.cmp(b))
    });
    let mut messages: Vec<(String, String)> = vec![];
    for (_, t) in &complete {
        for (id, text) in merged(t) {
            if let Some((_, old)) = messages.iter_mut().find(|(k, _)| k == &id) {
                old.push_str(&text)
            } else {
                messages.push((id, text))
            }
        }
    }
    let mut counts = HashMap::<String, u64>::new();
    let mut points = HashMap::new();
    for (id, text) in messages {
        let occurrence = counts.entry(text.clone()).or_default();
        *occurrence += 1;
        points.insert(
            id.clone(),
            ForkPoint {
                message_id: id,
                message_text: text,
                message_occurrence: *occurrence,
            },
        );
    }
    complete
        .into_iter()
        .filter_map(|(_, t)| {
            let (id, _) = merged(t).pop()?;
            Some((t["id"].as_str()?.to_string(), points.get(&id)?.clone()))
        })
        .collect()
}
pub fn avatar_id(seed: &str) -> String {
    let hash = seed.encode_utf16().fold(0x811c9dc5u32, |h, c| {
        (h ^ c as u32).wrapping_mul(0x01000193)
    });
    let i = hash % 25;
    format!("{}_{:02}", i / 5 + 1, i % 5 + 1)
}
pub fn moniker(id: &str) -> &'static str {
    const N: [&str; 25] = [
        "Aster", "Babbage", "Curie", "Darwin", "Euler", "Faraday", "Gauss", "Halley", "Hopper",
        "Iris", "Joule", "Kepler", "Lagrange", "Lovelace", "Maxwell", "Noether", "Ohm", "Pascal",
        "Quine", "Raman", "Sagan", "Turing", "Volta", "Weyl", "Zephyr",
    ];
    let i = id
        .split_once('_')
        .and_then(|(a, b)| {
            Some(
                (a.parse::<usize>().ok()?.checked_sub(1)?) * 5
                    + b.parse::<usize>().ok()?.checked_sub(1)?,
            )
        })
        .unwrap_or(0);
    N.get(i).copied().unwrap_or("Aster")
}
