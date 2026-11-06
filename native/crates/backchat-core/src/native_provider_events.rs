//! Provider-specific child-agent evidence from the original agent-runtime-adapters.ts.
//! These adapters require native structured identity, never a guessed tool title.
use serde_json::{Value, json};

fn text(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}
fn put(out: &mut Value, key: &str, v: &Value) {
    if text(v).is_some() {
        out[key] = v.clone();
    }
}
fn provider(agent: &str) -> &str {
    if agent.contains("codex") {
        "codex"
    } else if agent.contains("claude") || agent == "cc" || agent.starts_with("cc-") {
        "claude"
    } else if agent == "cursor-acp" {
        "cursor"
    } else {
        agent
    }
}
fn subtype(v: &Value) -> Option<&str> {
    text(v).or_else(|| text(&v["custom"]))
}

pub fn open_code_task(provider: &str, tool: &Value) -> Vec<Value> {
    let input = &tool["rawInput"];
    let output = &tool["rawOutput"];
    let metadata = &output["metadata"];
    if text(&input["description"]).is_none()
        || text(&input["prompt"]).is_none()
        || text(&input["subagent_type"]).is_none()
        || input.get("background").is_some_and(|v| !v.is_boolean())
        || text(&metadata["parentSessionId"]).is_none()
        || text(&metadata["sessionId"]).is_none()
    {
        return vec![];
    }
    let error = text(&output["error"]);
    let status = if tool["status"] == "failed" || error.is_some() {
        "error"
    } else if tool["status"] == "pending"
        || tool["status"] == "in_progress"
        || input["background"] == true
        || metadata["background"] == true
    {
        "running"
    } else {
        "complete"
    };
    let mut out = json!({"provider":provider,"operation":"subagent_spawn","childId":metadata["sessionId"],"task":input["description"],"agentType":input["subagent_type"],"status":status});
    if let Some(id) = tool.get("toolCallId") {
        out["toolCallId"] = id.clone();
    }
    if status == "error" {
        put(&mut out, "errorMessage", &output["error"]);
    }
    vec![out]
}
pub fn cursor_task(tool: &Value, context: Option<&Value>) -> Vec<Value> {
    let input = &tool["rawInput"];
    if !text(&input["_toolName"]).is_some_and(|s| s.to_lowercase() == "task") {
        return vec![];
    }
    let error = text(&tool["rawOutput"]["error"]);
    let status = if error.is_some() || tool["status"] == "failed" {
        "error"
    } else if tool["status"] == "completed" {
        "complete"
    } else {
        "running"
    };
    let child = context
        .and_then(|c| c.get("childId"))
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(|| {
            json!(format!(
                "cursor:{}",
                tool.get("toolCallId")
                    .map(|v| v
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| v.to_string()))
                    .unwrap_or("undefined".into())
            ))
        });
    let mut out =
        json!({"provider":"cursor","operation":"subagent_spawn","childId":child,"status":status});
    if let Some(id) = tool.get("toolCallId") {
        out["toolCallId"] = id.clone();
    }
    put(&mut out, "task", &input["description"]);
    if let Some(s) = subtype(&input["subagentType"]) {
        out["agentType"] = json!(s);
    }
    if status == "error" {
        put(&mut out, "errorMessage", &tool["rawOutput"]["error"]);
    }
    vec![out]
}
pub fn cursor_extension(event: &Value) -> Vec<Value> {
    if event["type"] != "acp.extension_request" || event["method"] != "cursor/task" {
        return vec![];
    }
    let p = &event["params"];
    if text(&p["toolCallId"]).is_none() || text(&p["agentId"]).is_none() {
        return vec![];
    }
    let mut out = json!({"provider":"cursor","operation":"subagent_spawn","toolCallId":p["toolCallId"],"childId":p["agentId"],"status":"running"});
    put(&mut out, "task", &p["description"]);
    if let Some(s) = subtype(&p["subagentType"]) {
        out["agentType"] = json!(s);
    }
    vec![out]
}
pub fn claude_raw(event: &Value) -> Vec<Value> {
    if event["type"] != "acp.extension_notification" || event["method"] != "_claude/sdkMessage" {
        return vec![];
    }
    let m = &event["params"]["message"];
    if m["type"] != "system" || text(&m["task_id"]).is_none() || text(&m["subagent_type"]).is_none()
    {
        return vec![];
    }
    let mut out = json!({"provider":"claude","operation":"claude_agent","childId":m["task_id"],"agentType":m["subagent_type"]});
    put(&mut out, "toolCallId", &m["tool_use_id"]);
    put(&mut out, "task", &m["description"]);
    if m["subtype"] == "task_started" {
        out["status"] = json!("running");
    } else if m["subtype"] == "task_progress" {
        let mut progress = json!({"kind":"subagent_progress","subagentType":m["subagent_type"]});
        for (src, dst) in [
            ("description", "description"),
            ("last_tool_name", "lastToolName"),
            ("summary", "summary"),
        ] {
            put(&mut progress, dst, &m[src]);
        }
        let usage = &m["usage"];
        if ["total_tokens", "tool_uses", "duration_ms"]
            .iter()
            .all(|k| usage[*k].as_f64().is_some_and(f64::is_finite))
        {
            progress["usage"] = json!({"totalTokens":usage["total_tokens"],"toolUses":usage["tool_uses"],"durationMs":usage["duration_ms"]});
        }
        out["progress"] = progress;
    } else {
        return vec![];
    }
    vec![out]
}

/// `tool` is the accumulated logical tool. Raw extension events are decoded independently.
pub fn detect(
    agent: &str,
    raw: &Value,
    tool: Option<&Value>,
    context: Option<&Value>,
) -> Vec<Value> {
    let normalized = agent.trim().to_lowercase();
    let p = provider(&normalized);
    let mut updates = match p {
        "cursor" => cursor_extension(raw),
        "claude" => claude_raw(raw),
        _ => vec![],
    };
    if let Some(tool) = tool {
        updates.extend(match p {
            "opencode" | "kilo" => open_code_task(p, tool),
            "cursor" => cursor_task(tool, context),
            _ => vec![],
        });
    }
    updates
}

/// Original Claude patch merge: non-null patch fields override the logical tool,
/// Claude metadata is merged one level, and a toolResponse replaces the prior response.
pub fn merge_claude_tool(patch: &Value, logical: &Value) -> Value {
    let mut merged = logical.as_object().cloned().unwrap_or_default();
    if let Some(p) = patch.as_object() {
        for (k, v) in p {
            if !v.is_null() {
                merged.insert(k.clone(), v.clone());
            }
        }
    }
    let mut meta = logical["meta"].as_object().cloned().unwrap_or_default();
    if let Some(p) = patch["meta"].as_object() {
        meta.extend(p.clone());
    }
    let mut claude = logical["meta"]["claudeCode"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    if let Some(p) = patch["meta"]["claudeCode"].as_object() {
        claude.extend(p.clone());
    }
    meta.insert("claudeCode".into(), Value::Object(claude));
    merged.insert("meta".into(), Value::Object(meta));
    Value::Object(merged)
}

/// Full provider tool dispatch, including the source's logical-tool selection rules.
pub fn tool_updates(
    agent: &str,
    patch: &Value,
    context: Option<&Value>,
    logical: Option<&Value>,
) -> Vec<Value> {
    let normalized = agent.trim().to_lowercase();
    match provider(&normalized) {
        "claude" => crate::native_agents::detect_claude_code_native_agent_tool_event(
            &logical
                .map(|l| merge_claude_tool(patch, l))
                .unwrap_or_else(|| patch.clone()),
            context,
        ),
        "codex" => crate::native_agents::detect_codex_native_agent_tool_event(
            logical.unwrap_or(patch),
            context,
        ),
        "cursor" => cursor_task(logical.unwrap_or(patch), context),
        p @ ("opencode" | "kilo") => open_code_task(p, logical.unwrap_or(patch)),
        _ => vec![],
    }
}
