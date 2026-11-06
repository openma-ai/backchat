//! Backchat's product event bridge. Source: src/shared/openma-event.ts.
//! Raw transport evidence and canonical presentation are retained together;
//! none of these notifications invents a session/prompt completion boundary.
pub mod auth;
pub mod enricher;
mod work_items;
use anyhow::Result;
use serde_json::{Value, json};
pub use work_items::{
    native_agent_reidentified, native_agent_transcript, native_agent_update, runtime_monitor_event,
    runtime_plan_update, runtime_work_item_update,
};
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
fn nonempty(v: &Value) -> Option<&Value> {
    v.as_str().filter(|s| !s.is_empty()).map(|_| v)
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64().is_some_and(|n| n != 0.),
        Value::String(v) => !v.is_empty(),
        _ => true,
    }
}
fn copy(out: &mut Value, key: &str, input: &Value, source: &str) {
    if let Some(value) = input.get(source) {
        out[key] = value.clone();
    }
}
fn copy_truthy(out: &mut Value, key: &str, input: &Value, source: &str) {
    if truthy(&input[source]) {
        out[key] = input[source].clone();
    }
}
fn first<'a>(values: &[&'a Value]) -> Option<&'a Value> {
    values.iter().find_map(|v| nonempty(v))
}
fn js(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) => "null".into(),
        Some(v) if v.is_object() => "[object Object]".into(),
        Some(v) => v.to_string(),
    }
}
fn event_id(prefix: &str, payload: Option<&Value>) -> String {
    let text = payload.map(Value::to_string).unwrap_or("undefined".into());
    let (mut high, mut low) = (0x811c9dc5u32, 0x9e3779b9u32);
    for code in text.encode_utf16() {
        high = (high ^ code as u32).wrapping_mul(0x01000193);
        low = (low ^ code as u32).wrapping_mul(0x85ebca6b);
    }
    format!("{prefix}:payload:{high:08x}{low:08x}")
}
fn source(options: &Value, harness: Option<&Value>) -> Value {
    json!({"kind":"harness","harness":harness.or_else(||options.get("harness")).cloned().unwrap_or(json!("unknown")),"adapter":options.get("adapter").cloned().unwrap_or(json!("acp"))})
}
fn base(message: &Value, options: &Value, harness: Option<&Value>) -> Value {
    let mut out = json!({"source":source(options,harness)});
    copy(&mut out, "session_id", message, "session_id");
    copy_truthy(&mut out, "turn_id", message, "turn_id");
    copy(&mut out, "occurred_at", options, "occurredAt");
    out
}
fn event(mut base: Value, kind: &str, data: Value) -> Result<Value> {
    base["type"] = json!(kind);
    base["data"] = data;
    crate::protocol::create_openma_event(&base)
}
fn raw(
    payload: &Value,
    options: &Value,
    kind: Option<&str>,
    method: &str,
    source: &str,
    reason: &str,
) -> Value {
    let mut out =
        json!({"kind":"raw","source":source,"method":method,"payload":payload,"reason":reason});
    copy(&mut out, "received_at", options, "occurredAt");
    if let Some(kind) = kind {
        out["event_type"] = json!(kind);
    }
    out
}
fn vendor(
    mut base: Value,
    harness: &Value,
    namespace: &str,
    name: &str,
    payload: &Value,
    correlation: Value,
) -> Result<Value> {
    base["type"] = json!("vendor.event");
    base["data"] = json!({"kind":"vendor","harness":harness,"namespace":namespace,"name":name,"correlation":correlation,"data":payload});
    crate::protocol::create_openma_event(&base)
}
fn adapter_meta(inner: &Value, outer: &Value) -> Option<Value> {
    let mut meta = if inner["_meta"].is_object() {
        inner["_meta"].clone()
    } else {
        json!({})
    };
    for value in [
        &inner["_openma.acp.notification"],
        &outer["_openma.acp.notification"],
    ] {
        if value.is_object() {
            if value["meta"].is_object() {
                meta["acp.notification"] = value["meta"].clone();
            }
            break;
        }
    }
    (!meta.as_object().unwrap().is_empty()).then_some(meta)
}
fn with_meta(mut data: Value, meta: &Option<Value>) -> Value {
    if let Some(meta) = meta {
        data["adapter_meta"] = meta.clone();
    }
    data
}
fn event_type(v: &Value) -> Option<&str> {
    v.get("sessionUpdate")
        .filter(|v| !v.is_null())
        .or(v.get("type").filter(|v| !v.is_null()))
        .or(v.get("event_type"))
        .and_then(Value::as_str)
}
fn inner(v: &Value) -> &Value {
    if v["update"].is_object() || v["update"].is_array() {
        &v["update"]
    } else {
        v
    }
}
fn tool(inner: &Value, raw_type: &str, meta: &Option<Value>) -> Option<(&'static str, Value)> {
    let id = first(&[&inner["toolCallId"], &inner["tool_call_id"], &inner["id"]])?;
    let empty = json!({});
    let metadata = meta.as_ref().unwrap_or(&empty);
    let explicit = s(&inner["status"]).to_lowercase();
    let terminal = &metadata["terminal_exit"];
    let exit = terminal
        .get("exit_code")
        .filter(|v| !v.is_null())
        .or(terminal.get("exitCode"));
    let derived = match explicit.as_str() {
        "completed" | "complete" => Some("completed"),
        "failed" | "error" => Some("failed"),
        "pending" => Some("pending"),
        "in_progress" => Some("in_progress"),
        _ => {
            if let Some(n) = exit.and_then(Value::as_f64) {
                Some(if n == 0. { "completed" } else { "failed" })
            } else if nonempty(&terminal["signal"]).is_some() {
                Some("failed")
            } else {
                None
            }
        }
    };
    let outcome = crate::tool_outcome::outcome(inner);
    let denied = outcome == Some(crate::tool_outcome::Outcome::Denied)
        || outcome == Some(crate::tool_outcome::Outcome::Failed) && derived == Some("completed");
    let kind = if denied || derived == Some("failed") {
        "tool.failed"
    } else if derived == Some("completed") {
        "tool.completed"
    } else if raw_type == "tool_call" {
        "tool.started"
    } else {
        "tool.progress"
    };
    let mut data = json!({"tool_call_id":id});
    for key in ["title", "kind"] {
        if inner[key].is_string() {
            data[key] = inner[key].clone();
        }
    }
    if denied {
        data["status"] = json!("failed")
    } else if let Some(status) = derived {
        data["status"] = json!(status)
    }
    if let Some(outcome) = outcome {
        data["outcome"] = json!(outcome);
    }
    if outcome == Some(crate::tool_outcome::Outcome::Denied) {
        data["reason"] = json!("denied")
    }
    if denied {
        let text = crate::tool_outcome::result_text(inner);
        if !text.is_empty() {
            data["error"] = json!(text);
        }
    }
    if let Some(name) = first(&[
        &metadata["claudeCode"]["toolName"],
        &inner["toolName"],
        &inner["tool_name"],
    ]) {
        data["tool_name"] = name.clone();
    }
    if let Some(reason) = nonempty(&metadata["claudeCode"]["nonExecutionKind"]) {
        data["reason"] = reason.clone();
    }
    if let Some(error) = nonempty(&metadata["claudeCode"]["userFeedback"]) {
        data["error"] = error.clone();
    }
    for (from, alternate, to) in [
        ("rawInput", "raw_input", "raw_input"),
        ("rawOutput", "raw_output", "raw_output"),
    ] {
        if let Some(v) = inner.get(from).or(inner.get(alternate)) {
            data[to] = v.clone();
        }
    }
    for key in ["content", "locations"] {
        if inner[key].is_array() {
            data[key] = inner[key].clone();
        }
    }
    if let Some(output) = first(&[
        &metadata["terminal_output"]["data"],
        &metadata["terminal_output_delta"]["data"],
    ]) {
        let mut value = json!({"kind":"terminal","data":output,"append":true});
        if let Some(id) = first(&[
            &metadata["terminal_output"]["terminal_id"],
            &metadata["terminal_output_delta"]["terminal_id"],
        ]) {
            value["terminal_id"] = id.clone();
        }
        data["output"] = value;
    } else if metadata["mcp_output_delta"]["data"].is_string() {
        data["output"] = json!({"kind":"mcp","data":metadata["mcp_output_delta"]["data"],"append":true,"separator":"\n"});
    }
    if metadata["terminal_exit"].is_object() || metadata["terminal_info"].is_object() {
        let mut value = json!({});
        if let Some(id) = first(&[
            &terminal["terminal_id"],
            &metadata["terminal_info"]["terminal_id"],
        ]) {
            value["terminal_id"] = id.clone();
        }
        if let Some(exit) = exit {
            value["exit_code"] = exit.clone();
        }
        copy(&mut value, "signal", terminal, "signal");
        data["terminal"] = value;
    }
    Some((kind, with_meta(data, meta)))
}
fn category(method: &str) -> &'static str {
    if method == "session/request_permission" {
        "permission"
    } else if method.starts_with("fs/") {
        "filesystem"
    } else if method.starts_with("terminal/") {
        "terminal"
    } else if method.starts_with("elicitation/") {
        "elicitation"
    } else if method.starts_with("mcp/") {
        "mcp"
    } else {
        "extension"
    }
}
fn notice(event: &Value) -> Option<Value> {
    let inner = inner(event);
    if inner["sessionUpdate"] != "agent_message_chunk" {
        return None;
    }
    let text = inner["content"]["text"].as_str()?;
    let phase = &inner["_meta"]["codex"]["phase"];
    let candidate = text.trim_start();
    if phase!="final_answer"&&regex::Regex::new(r"^Warning:\s*Skill descriptions were shortened to fit the (?:\d+%\s+)?skills context budget\.").unwrap().is_match(candidate){let first=regex::Regex::new(r"\r?\n[\t ]*\r?\n").unwrap().split(candidate).next().unwrap_or(candidate).trim();return Some(json!({"message":first,"tone":"warning"}))}
    if inner["_meta"]["piAcp"]["notify"]["level"] == "warning" && !text.trim().is_empty() {
        return Some(json!({"message":text.trim(),"tone":"warning"}));
    }
    None
}
fn session_info(inner: &Value) -> Option<(&'static str, Value)> {
    let codex = &inner["_meta"]["codex"];
    if codex.is_object() {
        if codex["closed"] == true {
            return Some(("session.terminated", json!({"reason":"provider_closed"})));
        }
        if codex["error"].is_object() {
            let error = &codex["error"];
            let evidence = auth::inspect(error);
            let mut data = json!({"provider_error":error});
            if evidence["terminal"] == true {
                copy(&mut data, "message", &evidence, "message");
                if evidence["authUnavailable"] == true || evidence["quotaUnavailable"] == true {
                    data["code"] = json!("auth_required");
                }
                let mut detail = json!({});
                for key in ["codexErrorInfo", "additionalDetails"] {
                    copy(&mut detail, key, error, key);
                }
                let text = evidence
                    .get("message")
                    .or_else(|| nonempty(&error["message"]));
                if text.is_some() || !detail.as_object().unwrap().is_empty() {
                    data["error_details"] = json!({"message":text.cloned().unwrap_or(json!("Provider error")),"data":detail});
                }
                return Some(("session.error", data));
            }
            data["retrying"] = json!(true);
            copy(&mut data, "message", &evidence, "notice");
            return Some(("session.running", data));
        }
        let status = s(&codex["threadStatus"]["type"]).to_lowercase();
        if matches!(status.as_str(), "active" | "running" | "idle") || status.contains("error") {
            let mut data = json!({"thread_status":codex["threadStatus"]});
            let kind = if status.contains("error") {
                data["message"] = json!(status);
                "session.error"
            } else if status == "idle" {
                "session.idle"
            } else {
                "session.running"
            };
            return Some((kind, data));
        }
        if codex["archived"].is_boolean() {
            return Some((
                "capability.updated",
                json!({"session_archived":codex["archived"]}),
            ));
        }
    }
    let pi = &inner["_meta"]["piAcp"];
    if pi["running"].is_boolean() {
        let mut data = json!({});
        if pi["queueDepth"].is_number() {
            data["queue_depth"] = pi["queueDepth"].clone();
        }
        return Some((
            if pi["running"] == true {
                "session.running"
            } else {
                "session.idle"
            },
            data,
        ));
    }
    None
}
fn acp(message: &Value, options: &Value) -> Result<Value> {
    let payload = &message["event"];
    let inner = inner(payload);
    let kind = event_type(payload);
    let mut b = base(message, options, None);
    copy(&mut b, "turn_id", message, "turn_id");
    b["event_id"] = json!(event_id(
        &format!(
            "acp:{}:{}",
            js(message.get("session_id")),
            js(message.get("turn_id"))
        ),
        Some(payload)
    ));
    b["raw"] = raw(payload, options, kind, "session/update", "acp", "unknown");
    if let Some(parent) = first(&[
        &inner["_meta"]["claudeCode"]["parentToolUseId"],
        &inner["parentToolUseId"],
        &inner["parent_tool_use_id"],
    ]) {
        b["parent_id"] = parent.clone();
    }
    let meta = adapter_meta(inner, payload);
    let text = first(&[
        &inner["content"]["text"],
        &inner["text"],
        &inner["delta"],
        &inner["content"],
    ]);
    let content = inner
        .get("content")
        .filter(|v| v.is_object() || v.is_array());
    let message_id = first(&[&inner["messageId"], &inner["message_id"]]);
    match kind.unwrap_or("") {
        "agent_message_chunk" if notice(payload).is_some() => {
            return event(
                b,
                "system.notice",
                with_meta(notice(payload).unwrap(), &meta),
            );
        }
        "user_message_chunk"
        | "user_message"
        | "agent_message_chunk"
        | "agent_message"
        | "agent_thought_chunk"
        | "agent_thought"
            if text.is_some() || content.is_some() =>
        {
            let mut data = json!({});
            if let Some(text) = text {
                data["text"] = text.clone();
            }
            if let Some(content) = content {
                data["content"] = content.clone();
            }
            if let Some(id) = message_id {
                data["message_id"] = id.clone();
            }
            if matches!(kind, Some("agent_message_chunk" | "agent_message"))
                && matches!(
                    inner["_meta"]["codex"]["phase"].as_str(),
                    Some("commentary" | "final_answer")
                )
            {
                data["phase"] = inner["_meta"]["codex"]["phase"].clone();
            }
            let kind = match kind.unwrap() {
                "user_message_chunk" | "user_message" => "user.message",
                "agent_message_chunk" => "agent.message_chunk",
                "agent_message" => "agent.message",
                _ => "agent.thinking",
            };
            return event(b, kind, with_meta(data, &meta));
        }
        "tool_call" | "tool_call_update" => {
            if let Some((kind, data)) = tool(inner, kind.unwrap(), &meta) {
                return event(b, kind, data);
            }
        }
        "tool_call_content_chunk" => {
            if let (Some(id), Some(content)) = (
                first(&[&inner["toolCallId"], &inner["tool_call_id"], &inner["id"]]),
                inner.get("content"),
            ) {
                return event(
                    b,
                    "tool.progress",
                    with_meta(json!({"tool_call_id":id,"content":[content]}), &meta),
                );
            }
        }
        "available_commands_update" => {
            return event(
                b,
                "command_catalog.updated",
                with_meta(
                    json!({"commands":inner.get("availableCommands").filter(|v|!v.is_null()).or(inner.get("available_commands").filter(|v|!v.is_null())).cloned().unwrap_or(json!([]))}),
                    &meta,
                ),
            );
        }
        "usage_update" => return event(b, "usage.updated", with_meta(inner.clone(), &meta)),
        "current_mode_update" | "config_option_update" | "session_info_update" => {
            if kind == Some("session_info_update") {
                if let Some((kind, data)) = session_info(inner) {
                    return event(b, kind, with_meta(data, &meta));
                }
            }
            return event(b, "capability.updated", with_meta(inner.clone(), &meta));
        }
        "state_update" => {
            let state = s(&inner["state"]).to_lowercase();
            if matches!(state.as_str(), "running" | "idle") {
                return event(
                    b,
                    if state == "running" {
                        "session.running"
                    } else {
                        "session.idle"
                    },
                    with_meta(json!({"state":state}), &meta),
                );
            }
        }
        "plan" | "plan_update" => return event(b, "plan.updated", with_meta(plan(inner), &meta)),
        "plan_removed" => {
            let mut data = json!({});
            if let Some(id) = first(&[&inner["planId"], &inner["plan_id"], &inner["id"]]) {
                data["plan_id"] = id.clone();
            }
            return event(b, "plan.removed", with_meta(data, &meta));
        }
        "acp.client_request"
        | "acp.client_response"
        | "acp.client_error"
        | "acp.client_notification" => {
            if let Some(method) = nonempty(&inner["method"]) {
                let callback = nonempty(&inner["requestId"]);
                if kind == Some("acp.client_notification") || callback.is_some() {
                    let method = s(method);
                    let mut data = json!({"method":method,"category":category(method)});
                    if let Some(id) = callback {
                        data["callback_id"] = id.clone();
                    }
                    for k in ["params", "result", "error"] {
                        copy(&mut data, k, inner, k);
                    }
                    b["raw"] = raw(payload, options, kind, method, "acp", "unknown");
                    return event(
                        b,
                        match kind.unwrap() {
                            "acp.client_request" => "callback.requested",
                            "acp.client_response" => "callback.completed",
                            "acp.client_error" => "callback.failed",
                            _ => "callback.notification",
                        },
                        data,
                    );
                }
            }
        }
        "acp.elicitation_complete" => {
            if let Some(method) = nonempty(&inner["method"]) {
                let mut data = json!({"method":method,"category":"elicitation"});
                copy(&mut data, "params", inner, "params");
                b["raw"] = raw(&inner["params"], options, kind, s(method), "acp", "unknown");
                return event(b, "callback.notification", data);
            }
        }
        "acp.mcp_notification" => {
            if let Some(method) = nonempty(&inner["method"]) {
                b.as_object_mut().unwrap().remove("raw");
                return event(
                    b,
                    "raw.event",
                    raw(
                        &inner["params"],
                        options,
                        kind,
                        s(method),
                        "acp",
                        "unsupported",
                    ),
                );
            }
        }
        "acp.extension_notification" | "acp.extension_request" => {
            if let Some(method) = nonempty(&inner["method"]) {
                let method = s(method);
                let p = &inner["params"];
                if kind == Some("acp.extension_request")
                    && s(&options["harness"]).to_lowercase().contains("cursor")
                {
                    if let Some(data) = cursor_plan(method, p) {
                        return event(b, "plan.updated", data);
                    }
                }
                let mut correlation = json!({"session_id":message["session_id"]});
                copy_truthy(&mut correlation, "turn_id", message, "turn_id");
                if let Some(id) = first(&[&p["agentId"], &p["taskId"]]) {
                    correlation["work_item_id"] = id.clone();
                }
                if let Some(parent) = nonempty(&p["toolCallId"]) {
                    correlation["parent_id"] = parent.clone();
                }
                return vendor(
                    b,
                    options.get("harness").unwrap_or(&json!("unknown")),
                    kind.unwrap(),
                    method,
                    &inner["params"],
                    correlation,
                );
            }
        }
        _ => {}
    }
    // Unsupported and future protocol data stays lossless.
    b.as_object_mut().unwrap().remove("raw");
    b.as_object_mut().unwrap().remove("parent_id");
    event(
        b,
        "raw.event",
        raw(
            payload,
            options,
            kind,
            "session/update",
            "acp",
            "unsupported",
        ),
    )
}
fn plan(inner: &Value) -> Value {
    let p = if inner["plan"].is_object() {
        &inner["plan"]
    } else {
        inner
    };
    let content = if p["content"].is_object() {
        &p["content"]
    } else {
        p
    };
    let id = first(&[&p["planId"], &p["plan_id"], &p["id"]]);
    let entries = [&inner["entries"], &p["entries"], &content["entries"]]
        .into_iter()
        .find(|v| v.is_array());
    let markdown = first(&[&content["markdown"], &content["content"]]);
    let uri = first(&[&p["uri"], &content["uri"]]);
    let mut data = json!({"representation":"items"});
    if let Some(entries) = entries {
        data["entries"] = entries.clone();
    } else if markdown.is_some() || uri.is_some() {
        data["representation"] = json!(if markdown.is_some() {
            "markdown"
        } else {
            "file"
        });
        let mut doc = json!({});
        if let Some(id) = id {
            doc["id"] = id.clone();
        }
        if nonempty(&p["title"]).is_some() {
            doc["title"] = p["title"].clone();
        }
        if let Some(markdown) = markdown {
            doc["markdown"] = markdown.clone();
        } else if let Some(uri) = uri {
            doc["uri"] = uri.clone();
        }
        data["document"] = doc;
    } else {
        data["update"] = inner.clone();
        return data;
    }
    if let Some(id) = id {
        data["plan_id"] = id.clone();
    }
    data
}
fn cursor_plan(method: &str, p: &Value) -> Option<Value> {
    let todos = p["todos"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|v| {
                    let content = nonempty(&v["content"])?;
                    let mut row = json!({"content":content});
                    for key in ["id", "status"] {
                        if let Some(v) = nonempty(&v[key]) {
                            row[key] = v.clone();
                        }
                    }
                    Some(row)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut meta = json!({"method":method});
    let mut data = json!({"representation":"items","entries":todos});
    if method == "cursor/update_todos" && p["todos"].is_array() {
        data["plan_id"] = json!("cursor-todos");
        data["update_mode"] = json!(if p["merge"] == true {
            "merge"
        } else {
            "replace"
        });
        if nonempty(&p["toolCallId"]).is_some() {
            meta["toolCallId"] = p["toolCallId"].clone();
        }
        if p["merge"].is_boolean() {
            meta["merge"] = p["merge"].clone();
        }
    } else if method == "cursor/create_plan"
        && p.is_object()
        && (nonempty(&p["plan"]).is_some() || !todos.is_empty())
    {
        if let Some(id) = nonempty(&p["toolCallId"]) {
            data["plan_id"] = id.clone();
        }
        if let Some(markdown) = nonempty(&p["plan"]) {
            data["representation"] = json!("markdown");
            let mut doc = json!({"markdown":markdown});
            if let Some(id) = nonempty(&p["toolCallId"]) {
                doc["id"] = id.clone();
            }
            if let Some(title) = nonempty(&p["name"]) {
                doc["title"] = title.clone();
            }
            data["document"] = doc;
        } else if let Some(title) = nonempty(&p["name"]) {
            meta["title"] = title.clone();
        }
        if let Some(overview) = nonempty(&p["overview"]) {
            meta["overview"] = overview.clone();
        }
        if p["isProject"].is_boolean() {
            meta["isProject"] = p["isProject"].clone();
        }
    } else {
        return None;
    }
    data["adapter_meta"] = meta;
    Some(data)
}

pub fn to_openma_event(message: &Value, options: &Value) -> Result<Value> {
    let kind = s(&message["type"]);
    if kind == "session.event" {
        return acp(message, options);
    }
    if kind == "session.native_subagent" {
        return work_items::native_subagent(message, options);
    }
    if kind == "session.background_process" {
        return work_items::background(message, options);
    }
    let mut b = base(message, options, None);
    let mut data = json!({});
    let session = js(message.get("session_id"));
    let turn = js(message.get("turn_id"));
    let event_kind = match kind {
        "session.ready" => {
            b["source"] = source(options, options.get("harness").or(message.get("agent_id")));
            b["event_id"] = json!(event_id(
                &format!("session-started:{session}"),
                message.get("acp_session_id")
            ));
            for key in [
                "acp_session_id",
                "agent_id",
                "cwd",
                "config_options",
                "protocol_version",
                "agent_info",
                "agent_capabilities",
            ] {
                copy(&mut data, key, message, key);
            }
            for key in [
                "auth",
                "additional_directories",
                "project_id",
                "modes",
                "session_setup_meta",
                "fork_support",
            ] {
                copy_truthy(&mut data, key, message, key);
            }
            copy_truthy(&mut data, "adapter_meta", message, "initialize_meta");
            let mut capabilities = json!({});
            for key in [
                "session_fork",
                "session_list",
                "session_delete",
                "session_resume",
                "session_close",
                "additional_directories",
                "logout",
                "providers",
                "nes",
                "steering",
            ] {
                copy(&mut capabilities, key, message, &format!("supports_{key}"));
            }
            if !capabilities.as_object().unwrap().is_empty() {
                data["capabilities"] = capabilities;
            }
            "session.started"
        }
        "session.permission_response"
        | "session.fs_write_response"
        | "session.elicitation_response" => {
            let (prefix, event_kind) = match kind {
                "session.permission_response" => {
                    ("permission-response", "user.permission_response")
                }
                "session.fs_write_response" => ("fs-write-response", "user.fs_write_response"),
                _ => ("elicitation-response", "user.elicitation_response"),
            };
            b["event_id"] = json!(event_id(
                &format!("{prefix}:{session}:{}", js(message.get("request_id"))),
                Some(message)
            ));
            b["source"] = json!({"kind":"user"});
            copy(&mut data, "request_id", message, "request_id");
            if kind == "session.permission_response" {
                copy(&mut data, "option_id", message, "option_id");
                copy(&mut data, "outcome", message, "outcome");
            } else if kind == "session.fs_write_response" {
                copy(&mut data, "path", message, "path");
                copy(&mut data, "outcome", message, "outcome");
            } else {
                copy(&mut data, "action", message, "action");
                for key in ["content", "mode", "elicitation_id"] {
                    copy_truthy(&mut data, key, message, key);
                }
                b["raw"] = transport_raw(message, options, "elicitation_response");
            }
            event_kind
        }
        "session.command_invoked" => {
            b["event_id"] = json!(event_id(
                &format!("command-invoked:{session}:{turn}"),
                Some(message)
            ));
            b["source"] = json!({"kind":"user"});
            data["input_kind"] = json!("command");
            copy(&mut data, "command", message, "command");
            copy_truthy(&mut data, "args", message, "args");
            copy(&mut data, "text", message, "text");
            b["raw"] = transport_raw(message, options, "command_invoked");
            "user.message"
        }
        "session.complete" => {
            b["event_id"] = json!(event_id(
                &format!("turn-completed:{session}:{turn}"),
                message.get("turn_id")
            ));
            for key in ["stop_reason", "usage"] {
                copy_truthy(&mut data, key, message, key);
            }
            copy_truthy(&mut data, "adapter_meta", message, "meta");
            "turn.completed"
        }
        "session.cancel_requested" | "session.cancelled" => {
            let prefix = if kind == "session.cancel_requested" {
                "user-interrupt"
            } else {
                "turn-cancelled"
            };
            b["event_id"] = json!(event_id(
                &format!("{prefix}:{session}:{turn}"),
                message.get("turn_id")
            ));
            data["reason"] = json!("user_stop");
            if kind == "session.cancel_requested" {
                b["source"] = json!({"kind":"user"});
                "user.interrupt"
            } else {
                "turn.cancelled"
            }
        }
        "session.tool_cancelled" => {
            b["event_id"] = json!(event_id(
                &format!(
                    "tool-cancelled:{session}:{turn}:{}",
                    js(message.get("tool_call_id"))
                ),
                Some(message)
            ));
            b["source"] = json!({"kind":"openma","adapter":"acp-client"});
            data["status"] = json!("cancelled");
            for key in ["tool_call_id", "reason"] {
                copy(&mut data, key, message, key);
            }
            b["raw"] = transport_raw(message, options, kind);
            "tool.cancelled"
        }
        "session.steering" => {
            b["event_id"] = json!(event_id(
                &format!("user-steering:{session}:{turn}"),
                Some(message)
            ));
            b["source"] = json!({"kind":"user"});
            for key in [
                "text",
                "active_turn_id",
                "requested_delivery",
                "effective_delivery",
                "delivery_degraded",
                "outcome",
            ] {
                copy(&mut data, key, message, key);
            }
            for key in ["content", "prompt_intent", "error"] {
                copy_truthy(&mut data, key, message, key);
            }
            "user.message"
        }
        "session.queue_update" => {
            b.as_object_mut().unwrap().remove("turn_id");
            copy_truthy(&mut b, "turn_id", message, "active_turn_id");
            b["event_id"] = json!(event_id(&format!("turn-queued:{session}"), Some(message)));
            for key in ["mode", "active_turn_id", "queued"] {
                copy(&mut data, key, message, key);
            }
            copy_truthy(&mut data, "steering_turn_ids", message, "steering_turn_ids");
            "turn.queued"
        }
        "session.error" => {
            b["event_id"] = json!(event_id(&format!("session-error:{session}"), Some(message)));
            copy(&mut data, "message", message, "message");
            for key in ["code", "error_details", "agent_id", "auth"] {
                copy_truthy(&mut data, key, message, key);
            }
            "session.error"
        }
        "session.disposed" => {
            b["event_id"] = json!(format!("session-terminated:{session}"));
            data["reason"] = json!("disposed");
            "session.terminated"
        }
        _ => return Ok(Value::Null),
    };
    event(b, event_kind, data)
}
fn transport_raw(message: &Value, options: &Value, kind: &str) -> Value {
    let mut raw = raw(message, options, Some(kind), "", "transport", "unknown");
    raw.as_object_mut().unwrap().remove("method");
    raw
}
pub fn attach_openma_event(message: &Value, options: &Value) -> Result<Value> {
    let event = to_openma_event(message, options)?;
    let mut message = message.clone();
    if !event.is_null() {
        message["openma_event"] = event;
    }
    Ok(message)
}
pub fn codex_provider_error(value: &Value) -> Value {
    let v = &inner(value)["_meta"]["codex"]["error"];
    if v.is_object() {
        v.clone()
    } else {
        Value::Null
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_product_event_bridge() {
        let rows: Vec<Value> =
            serde_json::from_str(include_str!("../../../fixtures/product-events-oracle.json"))
                .unwrap();
        for (index, row) in rows.iter().enumerate() {
            let a = &row["args"][0];
            let b = &row["args"][1];
            let actual = match s(&row["name"]) {
                "toOpenMAEvent" => to_openma_event(a, b),
                "attachOpenMAEvent" => attach_openma_event(a, b),
                "nativeAgentUpdateToOpenMAEvent" => native_agent_update(a, b),
                "nativeAgentTranscriptToOpenMAEvent" => native_agent_transcript(a, b),
                "nativeAgentReidentifiedToOpenMAEvent" => native_agent_reidentified(a, b),
                "runtimeWorkItemUpdateToOpenMAEvents" => runtime_work_item_update(a, b),
                "runtimeMonitorEventToOpenMAEvent" => runtime_monitor_event(a, b),
                "runtimePlanUpdateToOpenMAEvent" => runtime_plan_update(a, b),
                "codexProviderErrorFromSessionUpdate" => Ok(codex_provider_error(a)),
                other => panic!("Unexpected oracle function {other}"),
            }
            .unwrap();
            assert_eq!(actual, row["result"], "case {index}: {}", row["name"]);
        }
    }
}
