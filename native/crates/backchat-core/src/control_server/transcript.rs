//! Stable pollable transcript and last-turn summary, matching control/transcript.ts.
use crate::{storage::PersistedEvent, tool_outcome};
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
fn text(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}
fn put(v: &mut Value, k: &str, x: Option<&str>) {
    if let Some(x) = x {
        v[k] = json!(x)
    }
}
fn parse(s: &str) -> Value {
    serde_json::from_str::<Value>(s)
        .ok()
        .filter(Value::is_object)
        .unwrap_or(Value::Null)
}
pub fn timestamp(ts: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ts)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_default()
}
pub fn summary(rows: &[PersistedEvent]) -> Value {
    let mut outcome = "idle";
    let mut reply = String::new();
    let mut turn = String::new();
    for row in rows {
        let p = parse(&row.data);
        if let Some(next) = text(&p["turn_id"]).or(text(&p["data"]["turn_id"])) {
            if next != turn {
                turn = next.into();
                reply.clear();
                outcome = "idle"
            }
        }
        if row.r#type == "turn_cancelled" {
            outcome = "cancelled"
        }
        if row.r#type == "openma_event" {
            match p["type"].as_str().unwrap_or("") {
                "agent.message" | "agent.message_chunk" => {
                    if let Some(t) = text(&p["data"]["text"]) {
                        reply.push_str(t)
                    }
                }
                "turn.completed" => outcome = "complete",
                "turn.failed" | "session.error" => outcome = "error",
                "turn.cancelled" | "turn.interrupted" => outcome = "cancelled",
                _ => {}
            }
        }
    }
    let mut v = json!({"outcome":outcome});
    if !reply.trim().is_empty() {
        v["reply"] = json!(reply.trim())
    }
    v
}
pub fn from_history(rows: &[PersistedEvent], since: Option<&str>) -> Result<Vec<Value>> {
    let after = if let Some(s) = since.filter(|s| !s.is_empty()) {
        let n = js_number(s);
        if !n.is_finite() || n.fract() != 0. || n.abs() > 9007199254740991. {
            return Err(super::invalid(format!("Invalid transcript cursor: {s}")));
        }
        Some(n as i64)
    } else {
        None
    };
    let mut users = HashSet::new();
    let mut broker = HashSet::new();
    let mut requests = HashMap::new();
    let mut permissions = HashMap::new();
    for r in rows {
        let p = parse(&r.data);
        if r.r#type == "openma_event" && p["type"] == "user.message" {
            if let Some(t) = text(&p["data"]["text"]) {
                users.insert(t.to_string());
            }
        }
        let request = text(&p["request_id"]);
        let tool = text(&p["tool_call_id"]).or(text(&p["toolCallId"]));
        if matches!(
            r.r#type.as_str(),
            "permission_request" | "permission_response"
        ) {
            if let Some(id) = request {
                broker.insert(id.to_string());
            }
        }
        if r.r#type == "permission_request" {
            if let (Some(a), Some(b)) = (request, tool) {
                requests.insert(a.to_string(), b.to_string());
            }
        }
        if r.r#type == "permission_response" {
            if let Some(tool) = tool
                .map(str::to_string)
                .or_else(|| request.and_then(|id| requests.get(id).cloned()))
            {
                permissions.insert(tool,json!({"outcome":p["outcome"],"option_kind":p["option_kind"],"option_id":p["option_id"]}));
            }
        }
    }
    let mut events: Vec<Value> = vec![];
    for r in rows {
        if after.is_some_and(|n| r.seq <= n) {
            continue;
        }
        let p = parse(&r.data);
        let mut v = json!({"cursor":r.seq.to_string(),"timestamp":timestamp(r.ts)});
        let kind = p["type"].as_str().unwrap_or("");
        let d = &p["data"];
        let t = text(&d["text"]);
        match r.r#type.as_str() {
            "user_prompt" => {
                let Some(t) = text(&p["text"]).filter(|t| !users.contains(*t)) else {
                    continue;
                };
                v["role"] = json!("user");
                v["type"] = json!("text");
                v["text"] = json!(t)
            }
            "turn_cancelled" => {
                v["role"] = json!("system");
                v["type"] = json!("status");
                v["status"] = json!("cancelled");
                v["text"] = json!("turn cancelled")
            }
            "permission_request" | "permission_response" => {
                v["role"] = json!("system");
                v["type"] = json!("permission");
                put(&mut v, "text", text(&p["title"]));
                put(&mut v, "request_id", text(&p["request_id"]));
                put(
                    &mut v,
                    "tool_call_id",
                    text(&p["tool_call_id"]).or(text(&p["toolCallId"])),
                );
                put(
                    &mut v,
                    "status",
                    text(&p["outcome"]).or((r.r#type == "permission_request").then_some("pending")),
                );
                put(&mut v, "name", text(&p["option_id"]).or(text(&p["kind"])));
            }
            "openma_event" => match kind {
                "user.message"
                | "agent.message"
                | "agent.message_chunk"
                | "agent.thinking"
                | "agent.thought_chunk" => {
                    let Some(t) = t else { continue };
                    v["role"] = json!(if kind == "user.message" {
                        "user"
                    } else {
                        "assistant"
                    });
                    v["type"] = json!(
                        if matches!(kind, "agent.thinking" | "agent.thought_chunk") {
                            "thought"
                        } else {
                            "text"
                        }
                    );
                    v["text"] = json!(t)
                }
                "tool.call" | "tool.called" | "tool.start" | "tool.started" => {
                    v["role"] = json!("tool");
                    v["type"] = json!("tool_call");
                    v["status"] = json!("start");
                    put(&mut v, "text", t.or(text(&d["title"])));
                    put(
                        &mut v,
                        "name",
                        text(&d["tool_name"])
                            .or(text(&d["name"]))
                            .or(text(&d["title"]))
                            .or(text(&d["kind"])),
                    );
                    put(
                        &mut v,
                        "tool_call_id",
                        text(&d["tool_call_id"]).or(text(&d["toolCallId"])),
                    );
                }
                "tool.result" | "tool.completed" | "tool.failed" | "tool.cancelled" => {
                    let id = text(&d["tool_call_id"]).or(text(&d["toolCallId"]));
                    v["role"] = json!("tool");
                    v["type"] = json!("tool_result");
                    put(&mut v, "text", t);
                    put(
                        &mut v,
                        "name",
                        text(&d["tool_name"])
                            .or(text(&d["name"]))
                            .or(text(&d["title"])),
                    );
                    put(&mut v, "tool_call_id", id);
                    v["status"] = json!(result_status(
                        kind,
                        d,
                        id.and_then(|id| permissions.get(id))
                    ));
                }
                "turn.completed" | "turn.failed" | "turn.cancelled" | "turn.interrupted" => {
                    let (s, t) = match kind {
                        "turn.completed" => ("complete", "turn complete"),
                        "turn.failed" => ("error", "turn failed"),
                        _ => ("cancelled", "turn cancelled"),
                    };
                    v["role"] = json!("system");
                    v["type"] = json!("status");
                    v["status"] = json!(s);
                    v["text"] = json!(t)
                }
                _ if kind.contains("permission") => {
                    let id = text(&d["request_id"]).or(text(&d["requestId"]));
                    if id.is_some_and(|id| broker.contains(id)) {
                        continue;
                    }
                    v["role"] = json!("system");
                    v["type"] = json!("permission");
                    put(&mut v, "text", t);
                    put(&mut v, "request_id", id);
                    put(&mut v, "status", text(&d["outcome"]).or(text(&d["status"])));
                    put(
                        &mut v,
                        "name",
                        text(&d["option_id"]).or(text(&d["optionId"])),
                    );
                }
                _ => {
                    let Some(t) = t else { continue };
                    v["role"] = json!("system");
                    v["type"] = json!("status");
                    v["text"] = json!(t);
                    v["status"] = json!(kind)
                }
            },
            _ => continue,
        }
        if let Some(prev) = events.last_mut() {
            if prev["type"] == "status"
                && v["type"] == "status"
                && prev["status"] == "cancelled"
                && v["status"] == "cancelled"
            {
                prev["cursor"] = v["cursor"].clone();
                prev["timestamp"] = v["timestamp"].clone();
                continue;
            }
            if prev["role"] == "assistant"
                && v["role"] == "assistant"
                && prev["type"] == v["type"]
                && matches!(v["type"].as_str(), Some("text" | "thought"))
            {
                prev["text"] = json!(format!(
                    "{}{}",
                    prev["text"].as_str().unwrap_or(""),
                    v["text"].as_str().unwrap_or("")
                ));
                prev["cursor"] = v["cursor"].clone();
                prev["timestamp"] = v["timestamp"].clone();
                continue;
            }
        }
        events.push(v);
    }
    Ok(events)
}
fn result_status<'a>(kind: &str, d: &'a Value, p: Option<&Value>) -> String {
    if kind == "tool.cancelled" {
        return "cancelled".into();
    }
    let denied = p.is_some_and(|p| {
        matches!(
            p["outcome"].as_str().unwrap_or("").to_lowercase().as_str(),
            "cancelled" | "rejected" | "denied"
        ) || matches!(
            p["option_kind"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
                .as_str(),
            "reject_once" | "reject_always"
        ) || matches!(
            p["option_id"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
                .as_str(),
            "reject" | "reject-once" | "reject_once"
        )
    });
    if d["outcome"] == "denied" || denied {
        return "denied".into();
    }
    if kind == "tool.failed" || d["outcome"] == "failed" {
        return "failed".into();
    }
    let mut facts = json!({"status":d.get("status").cloned().unwrap_or(if kind=="tool.completed"{json!("completed")}else{Value::Null}),"rawOutput":d.get("raw_output").or(d.get("rawOutput")).or(d.get("text")).cloned().unwrap_or_default(),"content":d["content"],"error":d["error"]});
    if let Some(p) = p {
        facts["permission_outcome"] = p["outcome"].clone();
        facts["option_kind"] = p["option_kind"].clone();
        facts["option_id"] = p["option_id"].clone();
    }
    let derived = text(&d["outcome"]).map(str::to_owned).or_else(|| {
        tool_outcome::outcome(&facts)
            .and_then(|o| serde_json::to_value(o).ok())
            .and_then(|v| v.as_str().map(str::to_owned))
    });
    match derived.as_deref() {
        Some("ok") => "completed",
        Some("denied") => "denied",
        Some("failed") => "failed",
        Some("cancelled") => "cancelled",
        Some("finished") => "finished",
        _ if kind == "tool.result"
            && (text(&d["text"]).is_some() || text(&d["error"]).is_some()) =>
        {
            "completed"
        }
        _ => "finished",
    }
    .into()
}

fn js_number(s: &str) -> f64 {
    let s = s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if s.is_empty() {
        return 0.;
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0b", 2),
        ("0B", 2),
        ("0o", 8),
        ("0O", 8),
    ] {
        if let Some(t) = s.strip_prefix(prefix) {
            if t.is_empty() {
                return f64::NAN;
            }
            let mut n = 0.;
            for c in t.chars() {
                let Some(d) = c.to_digit(radix) else {
                    return f64::NAN;
                };
                n = n * radix as f64 + d as f64;
            }
            return n;
        }
    }
    s.parse::<f64>().unwrap_or(f64::NAN)
}
