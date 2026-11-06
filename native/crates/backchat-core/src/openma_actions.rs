//! Pending remote tool actions, preserving per-thread requested/resolved semantics.
use serde_json::{Value, json};
use std::collections::HashSet;
pub fn pending_actions(events: &[Value]) -> Vec<Value> {
    if let Some(event) = events.iter().rev().find(|e| e["pendingActions"].is_array()) {
        return event["pendingActions"].as_array().unwrap().clone();
    }
    let mut tools = std::collections::HashMap::new();
    let mut requested: Vec<(String, Vec<String>)> = vec![];
    let mut resolved = HashSet::new();
    for event in events {
        let kind = event["type"].as_str().unwrap_or("");
        if let Some(id) = event["id"].as_str().filter(|s| !s.is_empty()) {
            if matches!(
                kind,
                "agent.tool_use" | "agent.mcp_tool_use" | "agent.custom_tool_use"
            ) {
                tools.insert(id, event);
            }
        }
        let thread = event["session_thread_id"]
            .as_str()
            .unwrap_or("main")
            .to_string();
        if matches!(kind, "session.status_running" | "session.status_terminated") {
            requested.retain(|(id, _)| id != &thread);
        }
        if kind == "session.status_idle" {
            let ids = if event["stop_reason"]["type"] == "requires_action" {
                event["stop_reason"]["event_ids"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                vec![]
            };
            if let Some((_, old)) = requested.iter_mut().find(|(id, _)| id == &thread) {
                *old = ids;
            } else {
                requested.push((thread, ids));
            }
        }
        if matches!(
            kind,
            "user.tool_confirmation" | "agent.tool_result" | "agent.mcp_tool_result"
        ) {
            if let Some(id) = event["tool_use_id"].as_str() {
                resolved.insert(id);
            }
        }
        if kind == "user.custom_tool_result" {
            if let Some(id) = event["custom_tool_use_id"].as_str() {
                resolved.insert(id);
            }
        }
    }
    let mut seen = HashSet::new();
    requested.into_iter().flat_map(|(_,ids)|ids).filter(|id|seen.insert(id.clone())).filter_map(|id|tools.get(id.as_str()).filter(|_|!resolved.contains(id.as_str())).map(|event|json!({"id":id,"type":if event["type"]=="agent.custom_tool_use"{"custom_result"}else{"confirmation"},"event":event}))).collect()
}
pub fn runtime_permission(event: &Value, session_id: &str) -> Option<Value> {
    let action = &event["input"]["_openma"];
    let id = event["id"].as_str().filter(|s| !s.is_empty())?;
    if event["type"] != "agent.custom_tool_use"
        || action["type"] != "runtime_action"
        || action["method"] != "session/request_permission"
    {
        return None;
    }
    let params = &action["params"];
    let options = params["options"].as_array()?;
    if options.is_empty() {
        return None;
    }
    let mut normalized = vec![];
    for option in options {
        let id = option["optionId"].as_str().filter(|s| !s.is_empty())?;
        let name = option["name"].as_str()?;
        let kind = option["kind"].as_str()?;
        if !matches!(
            kind,
            "allow_once" | "allow_always" | "reject_once" | "reject_always"
        ) {
            return None;
        }
        normalized.push(json!({"optionId":id,"name":name,"kind":kind}));
    }
    let mut presentation = json!({"title":params["toolCall"]["title"].as_str().unwrap_or(event["name"].as_str().unwrap_or("Runner permission"))});
    if let Some(kind) = params["toolCall"]["kind"].as_str() {
        presentation["kind"] = json!(kind);
    }
    let mut result = json!({"requestId":id,"sessionId":session_id,"options":normalized,"presentation":presentation});
    if let Some(tool) = params.get("toolCall") {
        result["toolCall"] = tool.clone();
    }
    Some(result)
}
