//! Port of src/shared/tool-outcome.ts. A completed call is not necessarily success.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Ok,
    Denied,
    Failed,
    Cancelled,
    Finished,
}
fn lower(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_lowercase()
}
fn coalesce<'a>(a: &'a Value, b: &'a Value) -> &'a Value {
    if a.is_null() { b } else { a }
}
fn error_result(v: &Value) -> bool {
    v["isError"] == true || v["is_error"] == true
}
fn push_text(out: &mut Vec<String>, v: &Value) {
    match v {
        Value::String(s) if !s.trim().is_empty() => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|v| push_text(out, v)),
        Value::Object(o) => {
            for key in ["text", "message", "error"] {
                if let Some(v @ Value::String(_)) = o.get(key) {
                    push_text(out, v);
                }
            }
            if let Some(v) = o.get("content") {
                push_text(out, v);
            }
            if let Some(v) = o.get("data").filter(|v| !v.is_object() && !v.is_array()) {
                push_text(out, v);
            }
        }
        _ => {}
    }
}
pub fn result_text(v: &Value) -> String {
    let mut parts = Vec::new();
    push_text(&mut parts, coalesce(&v["rawOutput"], &v["raw_output"]));
    push_text(&mut parts, &v["error"]);
    push_text(&mut parts, &v["text"]);
    if v["content"].is_array() {
        push_text(&mut parts, &v["content"]);
    }
    parts.join("\n").trim().to_string()
}
pub fn outcome(v: &Value) -> Option<Outcome> {
    let wire = lower(&v["status"]);
    let exit = if v["_meta"]["terminal_exit"].is_object() {
        &v["_meta"]["terminal_exit"]
    } else {
        &v["terminal"]
    };
    let exit = coalesce(&exit["exit_code"], &exit["exitCode"]).as_f64();
    if !matches!(
        wire.as_str(),
        "completed" | "complete" | "failed" | "error" | "cancelled" | "canceled"
    ) && exit.is_none()
    {
        return None;
    }
    if matches!(wire.as_str(), "cancelled" | "canceled") {
        return Some(Outcome::Cancelled);
    }
    if matches!(wire.as_str(), "failed" | "error") {
        return Some(Outcome::Failed);
    }
    let permission = lower(&v["permission_outcome"]);
    let kind = lower(coalesce(&v["option_kind"], &v["permission_option_kind"]));
    let option = lower(coalesce(&v["option_id"], &v["permission_option"]));
    if matches!(permission.as_str(), "cancelled" | "rejected" | "denied")
        || matches!(kind.as_str(), "reject_once" | "reject_always")
        || matches!(option.as_str(), "reject" | "reject-once" | "reject_once")
    {
        return Some(Outcome::Denied);
    }
    if let Some(code) = exit {
        return Some(if code == 0. {
            Outcome::Ok
        } else {
            Outcome::Failed
        });
    }
    let raw = coalesce(&v["rawOutput"], &v["raw_output"]);
    if error_result(raw) {
        return Some(Outcome::Failed);
    }
    let text = result_text(v).to_lowercase();
    if [
        "write permission denied",
        "permission denied",
        "user rejected",
        "rejected by user",
    ]
    .iter()
    .any(|p| text.contains(p))
    {
        return Some(Outcome::Denied);
    }
    if regex::Regex::new(r"^(error|failed)\b")
        .unwrap()
        .is_match(text.trim())
    {
        return Some(Outcome::Failed);
    }
    if permission == "selected" && matches!(kind.as_str(), "allow_once" | "allow_always") {
        return Some(Outcome::Ok);
    }
    if !text.is_empty()
        || raw.as_object().is_some_and(|o| !o.is_empty())
        || v["content"].as_array().is_some_and(|a| {
            a.iter()
                .any(|v| v["type"] == "diff" || v["type"] == "terminal")
        })
    {
        return Some(Outcome::Ok);
    }
    Some(Outcome::Finished)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn completed_is_not_success_and_permission_takes_precedence() {
        assert_eq!(
            outcome(&json!({"status":"completed"})),
            Some(Outcome::Finished)
        );
        assert_eq!(
            outcome(
                &json!({"status":"completed", "permission_outcome":"denied", "terminal":{"exitCode":0}})
            ),
            Some(Outcome::Denied)
        );
        assert_eq!(
            outcome(&json!({"status":"completed", "rawOutput":{"isError":true}})),
            Some(Outcome::Failed)
        );
        assert_eq!(outcome(&json!({"status":"in_progress"})), None);
        assert_eq!(
            outcome(&json!({"status":"completed", "content":[{"type":"diff"}]})),
            Some(Outcome::Ok)
        );
    }
}
