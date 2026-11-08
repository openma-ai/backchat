//! Presentation-only source RawEventInspector.tsx and Codex internal review filter.
//! Unrecognized canonical messages remain semantic events, never generic cards.
use serde_json::{Value, json};
fn string(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty())
}
fn record(v: Option<&Value>) -> Option<&Value> {
    v.filter(|v| v.is_object())
}
fn classification(ty: &str) -> Option<&'static str> {
    match ty {
        "acp.mcp_notification" => Some("mcp-extension"),
        "acp.extension_notification" | "acp.extension_request" => Some("vendor-raw"),
        _ => None,
    }
}
fn inspect(kind: &str, method: &str, ty: &str, payload: Option<&Value>) -> Value {
    let status = string(payload.and_then(|v| v.get("status")))
        .or_else(|| string(payload.and_then(|v| v.get("phase"))))
        .unwrap_or("received");
    let mut out = json!({"kind":kind,"method":method,"type":ty,"status":status});
    if let Some(payload) = payload {
        out["payload"] = payload.clone();
        if let Some(error) = payload
            .get("error")
            .filter(|v| !v.is_null())
            .or_else(|| payload.get("errorMessage").filter(|v| !v.is_null()))
            .or_else(|| payload.get("error_message"))
        {
            out["error"] = error.clone();
        }
    }
    out
}
pub fn inspect_raw_payload(payload: &Value) -> Option<Value> {
    if !payload.is_object() {
        return None;
    }
    if payload["type"] == "vendor.event" {
        let data = record(payload.get("data"))?;
        if data["kind"] != "vendor" {
            return None;
        }
        let ty = string(data.get("namespace")).unwrap_or("vendor.event");
        return Some(inspect(
            classification(ty)?,
            string(data.get("name")).unwrap_or("(unknown)"),
            ty,
            data.get("data"),
        ));
    }
    if payload["type"] == "raw.event" {
        let data = record(payload.get("data"))?;
        if data["kind"] != "raw" {
            return None;
        }
        let ty = string(data.get("event_type")).unwrap_or("raw.event");
        return Some(inspect(
            classification(ty)?,
            string(data.get("method")).unwrap_or("(unknown)"),
            ty,
            data.get("payload"),
        ));
    }
    if payload["schema"] == "oma.event.v1" || payload["schema_version"] == "oma.event.v1" {
        return None;
    }
    let inner = record(payload.get("update")).unwrap_or(payload);
    let ty = string(inner.get("type"))
        .or_else(|| string(inner.get("sessionUpdate")))
        .or_else(|| string(inner.get("event_type")))?;
    let data = inner
        .get("params")
        .filter(|v| !v.is_null())
        .or_else(|| inner.get("payload").filter(|v| !v.is_null()))
        .unwrap_or(inner);
    Some(inspect(
        classification(ty)?,
        string(inner.get("method")).unwrap_or("session/update"),
        ty,
        Some(data),
    ))
}
/// Uses structured provider identity and review fields, never a magic tool title.
/// Call before interruption settling so historical routine reviews stay hidden.
pub fn internal_tool_activity(agent_id: &str, tool: &Value) -> bool {
    if !agent_id.trim().to_lowercase().contains("codex") {
        return false;
    }
    if matches!(
        tool["status"].as_str(),
        Some("failed" | "denied" | "cancelled")
    ) {
        return false;
    }
    let Some(payload) = record(tool.get("rawOutput")).or_else(|| record(tool.get("rawInput")))
    else {
        return false;
    };
    ["reviewId", "threadId", "turnId"]
        .iter()
        .all(|k| payload[*k].is_string())
        && payload["review"].is_object()
        && payload["action"].is_object()
        && matches!(
            payload["review"]["status"].as_str(),
            Some("inProgress" | "approved")
        )
}
/// Source session-plan.ts normalized plan card; the fallback source tool is
/// hidden only for the exact Claude adapter identity used by the product.
pub fn plan_document(snapshot: &Value, agent_id: &str) -> Option<Value> {
    let doc = &snapshot["planDocument"];
    if doc["markdown"].as_str().is_some_and(|s| !s.is_empty()) {
        let mut out = json!({"markdown":doc["markdown"]});
        for k in ["id", "title"] {
            if doc[k].as_str().is_some_and(|s| !s.is_empty()) {
                out[k] = doc[k].clone();
            }
        }
        return Some(out);
    }
    if let Some(uri) = doc["uri"].as_str().filter(|s| !s.is_empty()) {
        let mut out = json!({"title":doc.get("title").filter(|v|!v.is_null()).cloned().unwrap_or(json!("Plan file")),"markdown":format!("[Open plan file]({uri})"),"uri":uri});
        if doc["id"].as_str().is_some_and(|s| !s.is_empty()) {
            out["id"] = doc["id"].clone()
        }
        return Some(out);
    }
    if agent_id != "claude-acp" {
        return None;
    }
    let tool = snapshot["tools"].as_array()?.iter().rev().find(|t| {
        t["toolName"] == "ExitPlanMode"
            && t["rawInput"].is_object()
            && t["rawInput"]["plan"].is_string()
    })?;
    let markdown = tool["rawInput"]["plan"].as_str()?;
    static TITLE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let title = TITLE
        .get_or_init(|| regex::Regex::new(r"(?m)^\s*#\s+(.+?)\s*$").unwrap())
        .captures(markdown)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str())
        .unwrap_or("Plan");
    Some(
        json!({"id":tool["toolCallId"],"sourceToolCallId":tool["toolCallId"],"title":title,"markdown":markdown}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_plan_document_oracle() {
        let rows: Value =
            serde_json::from_str(include_str!("../../../fixtures/protocol-inspector.json"))
                .unwrap();
        for (i, row) in rows["plans"].as_array().unwrap().iter().enumerate() {
            assert_eq!(
                plan_document(&row["snapshot"], row["agent"].as_str().unwrap())
                    .unwrap_or(Value::Null),
                row["expected"],
                "original plan {i}"
            );
        }
    }
    #[test]
    fn original_protocol_inspector_oracle() {
        let rows: Value =
            serde_json::from_str(include_str!("../../../fixtures/protocol-inspector.json"))
                .unwrap();
        for (i, row) in rows["raw"].as_array().unwrap().iter().enumerate() {
            assert_eq!(
                json!(
                    inspect_raw_payload(&row["payload"])
                        .into_iter()
                        .collect::<Vec<_>>()
                ),
                row["expected"],
                "original inspector {i}: {}",
                row["payload"]
            );
        }
    }
    #[test]
    fn original_internal_review_oracle() {
        let rows: Value =
            serde_json::from_str(include_str!("../../../fixtures/protocol-inspector.json"))
                .unwrap();
        for (i, row) in rows["reviews"].as_array().unwrap().iter().enumerate() {
            assert_eq!(
                internal_tool_activity(row["provider"].as_str().unwrap(), &row["tool"]),
                row["expected"].as_bool().unwrap(),
                "original review {i}"
            );
        }
    }
    #[test]
    fn projector_retains_inspector_events_without_changing_semantic_snapshot() {
        let mut p = crate::turn::TurnProjector::new();
        let before = p.snapshot();
        let event = json!({"schema_version":"oma.event.v1","type":"vendor.event","data":{"kind":"vendor","namespace":"acp.extension_request","name":"_fixture/request","data":{"status":"failed","error":"retained"}}});
        p.apply(event);
        assert_eq!(p.snapshot(), before);
        assert_eq!(p.raw_protocol_events().len(), 1);
        assert_eq!(p.raw_protocol_events()[0]["error"], "retained");
    }
}
