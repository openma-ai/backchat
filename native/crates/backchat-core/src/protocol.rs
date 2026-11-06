//! Exact portable-JSON mappings from @openma/common 0.11.1 protocol decoders.
//! Native direct transports share these canonical facts with the ACP projection.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
fn object() -> Value {
    json!({})
}
fn copy(to: &mut Value, key: &str, from: &Value, source: &str) {
    if let Some(v) = from.get(source) {
        to[key] = v.clone();
    }
}
fn present(to: &mut Value, key: &str, value: Option<&Value>) {
    if let Some(v) = value {
        to[key] = v.clone();
    }
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64().is_some_and(|v| v != 0.0),
        Value::String(v) => !v.is_empty(),
        _ => true,
    }
}
fn optional_truthy(to: &mut Value, key: &str, from: &Value, source: &str) {
    if let Some(value) = from.get(source).filter(|v| truthy(v)) {
        to[key] = value.clone();
    }
}
fn string(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) => "null".into(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| {
                if v.is_null() {
                    String::new()
                } else {
                    string(Some(v))
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".into(),
        Some(v) => v.to_string(),
    }
}
fn coalesce<'a>(first: Option<&'a Value>, second: Option<&'a Value>) -> Option<&'a Value> {
    first.filter(|v| !v.is_null()).or(second)
}
fn now(context: &Value) -> Value {
    context.get("now").cloned().unwrap_or_else(|| {
        json!(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    })
}
pub fn create_openma_event(input: &Value) -> Result<Value> {
    ensure!(input.is_object(), "Canonical event input must be an object");
    let mut event = json!({"schema":"oma.event.v1","schema_version":"oma.event.v1"});
    for (key, value) in input.as_object().unwrap() {
        event[key] = value.clone();
    }
    Ok(event)
}
fn vendor(
    mut envelope: Value,
    harness: &str,
    namespace: &str,
    name: Value,
    data: Value,
    correlation: Option<Value>,
) -> Result<Value> {
    envelope["type"] = json!("vendor.event");
    envelope["data"] =
        json!({"kind":"vendor","harness":harness,"namespace":namespace,"name":name,"data":data});
    if let Some(c) = correlation {
        envelope["data"]["correlation"] = c;
    }
    create_openma_event(&envelope)
}
fn content_text(value: &Value, separator: &str, managed: bool) -> String {
    if let Some(text) = value.as_str() {
        return text.into();
    }
    value
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|block| {
                    if managed {
                        block["text"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                    } else {
                        Some(string(coalesce(block.get("text"), Some(&json!("")))))
                    }
                })
                .collect::<Vec<_>>()
                .join(separator)
        })
        .unwrap_or_default()
}
fn envelope(
    context: &Value,
    id: Value,
    source: Value,
    occurred: Option<Value>,
    turn: Option<&Value>,
) -> Value {
    let mut result = json!({"event_id":id,"source":source});
    copy(&mut result, "session_id", context, "sessionId");
    if let Some(time) = occurred {
        result["occurred_at"] = time
    }
    if let Some(turn) = turn.filter(|t| truthy(t)) {
        result["turn_id"] = turn.clone()
    }
    result
}
fn canonical(mut envelope: Value, kind: &str, data: Value) -> Result<Value> {
    envelope["type"] = json!(kind);
    envelope["data"] = data;
    create_openma_event(&envelope)
}
fn managed_envelope(event: &Value, context: &Value) -> Value {
    let mut result = object();
    copy(&mut result, "event_id", event, "id");
    copy(&mut result, "session_id", context, "sessionId");
    if event["session_thread_id"]
        .as_str()
        .is_some_and(|s| !s.is_empty())
    {
        copy(&mut result, "session_thread_id", event, "session_thread_id")
    };
    optional_truthy(&mut result, "turn_id", context, "turnId");
    result["source"] =
        json!({"kind":"harness","harness":"managed-agents","adapter":"managed-events"});
    present(
        &mut result,
        "occurred_at",
        event
            .get("processed_at")
            .filter(|v| v.is_string())
            .or(context.get("ingestedAt")),
    );
    optional_truthy(&mut result, "ingested_at", context, "ingestedAt");
    copy(&mut result, "seq", context, "seq");
    result
}
fn managed_raw(mut base: Value, event: &Value, context: &Value, reason: &str) -> Result<Value> {
    base["type"] = json!("raw.event");
    let mut data = json!({"kind":"raw","source":"adapter","payload":event,"reason":reason});
    optional_truthy(&mut data, "event_type", event, "type");
    let received = coalesce(context.get("ingestedAt"), event.get("processed_at"));
    present(
        &mut data,
        "received_at",
        coalesce(received, base.get("occurred_at")),
    );
    base["data"] = data;
    create_openma_event(&base)
}
fn managed_result(event: Value, fidelity: &str, diagnostics: Value) -> Value {
    json!({"fidelity":fidelity,"diagnostics":diagnostics,"event":event})
}
pub fn decode_managed_session_event(event: &Value, context: &Value) -> Result<Value> {
    let kind = event["type"].as_str().unwrap_or("undefined");
    let mut base = managed_envelope(event, context);
    if !event["id"].as_str().is_some_and(|s| !s.is_empty()) {
        base["event_id"] = json!(format!(
            "managed:{kind}:{}",
            string(coalesce(context.get("seq"), Some(&json!("unsequenced"))))
        ));
        return Ok(managed_result(
            managed_raw(base, event, context, "malformed")?,
            "unsupported",
            json!([{"code":"managed_event_malformed","message":format!("Managed Agents event {kind} is missing required id")}]),
        ));
    }
    let mut data = object();
    let mut canonical_type = kind;
    let mut fidelity = "exact";
    let mut diagnostics = json!([]);
    match kind {
        "agent.tool_use" | "agent.custom_tool_use" | "agent.mcp_tool_use" => {
            canonical_type = "tool.started";
            copy(&mut data, "tool_call_id", event, "id");
            copy(&mut data, "tool_name", event, "name");
            data["kind"] = json!(if kind == "agent.mcp_tool_use" {
                "mcp"
            } else if kind == "agent.custom_tool_use" {
                "custom"
            } else {
                "builtin"
            });
            data["status"] = json!("in_progress");
            copy(&mut data, "raw_input", event, "input");
            data["adapter_meta"] = json!({"managed_event_type":kind});
            for key in ["mcp_server_name", "evaluated_permission"] {
                if event[key].is_string() {
                    copy(&mut data["adapter_meta"], key, event, key);
                }
            }
        }
        "agent.tool_result"
        | "agent.mcp_tool_result"
        | "user.tool_result"
        | "user.custom_tool_result" => {
            let failed = event["is_error"] == true;
            let mcp = kind == "agent.mcp_tool_result";
            let custom = kind == "user.custom_tool_result";
            let user = kind.starts_with("user.");
            canonical_type = if failed {
                "tool.failed"
            } else {
                "tool.completed"
            };
            copy(
                &mut data,
                "tool_call_id",
                event,
                if mcp {
                    "mcp_tool_use_id"
                } else if custom {
                    "custom_tool_use_id"
                } else {
                    "tool_use_id"
                },
            );
            data["status"] = json!(if failed { "failed" } else { "completed" });
            copy(&mut data, "raw_output", event, "content");
            copy(&mut data, "content", event, "content");
            data["output"] = json!({"kind":if mcp{"mcp"}else{"structured"}});
            copy(&mut data["output"], "data", event, "content");
            if failed {
                data["error"] = json!(content_text(&event["content"], "\n", true))
            }
            data["adapter_meta"] = json!({"is_error":failed,"managed_event_type":kind});
            if user {
                base["source"]["kind"] = json!("user");
                data["kind"] = json!(if custom { "custom" } else { "builtin" });
            }
        }
        "session.status_running"
        | "session.status_rescheduled"
        | "session.status_idle"
        | "session.status_terminated" => {
            canonical_type = match kind {
                "session.status_running" => "session.running",
                "session.status_rescheduled" => "session.rescheduled",
                "session.status_idle" => "session.idle",
                _ => "session.terminated",
            };
            data["adapter_meta"] = json!({"managed_event_type":kind});
            if kind == "session.status_idle" {
                copy(&mut data, "stop_reason", event, "stop_reason")
            }
        }
        "session.error" => {
            let error = &event["error"];
            copy(&mut data, "message", error, "message");
            copy(&mut data, "code", error, "type");
            copy(&mut data, "retry_status", error, "retry_status");
            copy(&mut data, "error", event, "error");
            data["adapter_meta"] = json!({"managed_event_type":kind});
        }
        "session.usage" => {
            canonical_type = "usage.updated";
            for key in ["usage", "budget"] {
                copy(&mut data, key, event, key)
            }
            data["adapter_meta"] = json!({"managed_event_type":kind});
        }
        "session.updated" => {
            for key in ["title", "metadata", "budget", "agent"] {
                copy(&mut data, key, event, key)
            }
            copy(&mut data, "updated_at", event, "processed_at");
            data["adapter_meta"] = json!({"managed_event_type":kind});
        }
        "agent.message" | "system.message" | "user.message" => {
            copy(&mut data, "message_id", event, "id");
            data["text"] = json!(content_text(&event["content"], "\n", true));
            copy(&mut data, "content", event, "content");
            if kind == "system.message" {
                base["source"]["kind"] = json!("system");
            }
            if kind == "user.message" && !event["processed_at"].is_string() {
                fidelity = "lossy";
                diagnostics = json!([{"code":"managed_event_timestamp_missing","message":format!("Managed Agents event {} has no processed_at; used ingestedAt",string(event.get("id")))}]);
            }
        }
        "agent.thinking" => {
            copy(&mut data, "message_id", event, "id");
            data["adapter_meta"] = json!({"managed_event_type":kind,"progress_signal":true});
        }
        "user.tool_confirmation" => {
            canonical_type = "user.permission_response";
            base["source"]["kind"] = json!("user");
            copy(&mut data, "tool_call_id", event, "tool_use_id");
            copy(&mut data, "decision", event, "result");
            if event["deny_message"].is_string() {
                copy(&mut data, "message", event, "deny_message");
            }
            data["adapter_meta"] = json!({"managed_event_type":kind});
        }
        "user.interrupt" => {
            base["source"]["kind"] = json!("user");
            data["adapter_meta"] = json!({"managed_event_type":kind});
        }
        "user.define_outcome" => {
            canonical_type = "outcome.defined";
            base["source"]["kind"] = json!("user");
            for key in ["outcome_id", "description", "rubric", "max_iterations"] {
                copy(&mut data, key, event, key)
            }
            data["adapter_meta"] = json!({"managed_event_type":kind});
        }
        "span.outcome_evaluation_start"
        | "span.outcome_evaluation_ongoing"
        | "span.outcome_evaluation_end" => {
            canonical_type = match kind {
                "span.outcome_evaluation_start" => "outcome.evaluation_started",
                "span.outcome_evaluation_ongoing" => "outcome.evaluation_progress",
                _ => "outcome.evaluation_completed",
            };
            for key in ["outcome_id", "iteration", "usage"] {
                copy(&mut data, key, event, key)
            }
            for key in ["outcome_evaluation_start_id", "result", "explanation"] {
                if event[key].is_string() {
                    copy(&mut data, key, event, key)
                }
            }
            data["adapter_meta"] = json!({"managed_event_type":kind});
        }
        "agent.thread_context_compacted"
        | "agent.thread_message_received"
        | "agent.thread_message_sent"
        | "session.deleted"
        | "session.thread_created"
        | "session.thread_status_idle"
        | "session.thread_status_rescheduled"
        | "session.thread_status_running"
        | "session.thread_status_terminated"
        | "span.model_request_end"
        | "span.model_request_start" => {
            let mut correlation = object();
            copy(&mut correlation, "session_id", context, "sessionId");
            optional_truthy(&mut correlation, "turn_id", context, "turnId");
            return Ok(managed_result(
                vendor(
                    base,
                    "managed-agents",
                    "session-events",
                    json!(kind),
                    event.clone(),
                    Some(correlation),
                )?,
                "exact",
                json!([]),
            ));
        }
        _ => {
            return Ok(managed_result(
                managed_raw(base, event, context, "unsupported")?,
                "unsupported",
                json!([{"code":"managed_event_unsupported","message":format!("Unsupported Managed Agents event type: {kind}")}]),
            ));
        }
    }
    Ok(managed_result(
        canonical(base, canonical_type, data)?,
        fidelity,
        diagnostics,
    ))
}
pub fn decode_managed_stream_event(event: &Value, context: &Value) -> Result<Value> {
    match event["type"].as_str() {
        Some("event_start") => {
            let id = format!("{}:start", string(event["event"].get("id")));
            let mut base = managed_envelope(&object(), context);
            base["event_id"] = json!(id);
            let mut correlation = object();
            copy(&mut correlation, "session_id", context, "sessionId");
            optional_truthy(&mut correlation, "turn_id", context, "turnId");
            Ok(managed_result(
                vendor(
                    base,
                    "managed-agents",
                    "stream",
                    json!("event_start"),
                    event.clone(),
                    Some(correlation),
                )?,
                "exact",
                json!([]),
            ))
        }
        Some("event_delta") => {
            let id = event.get("event_id");
            let delta = &event["delta"];
            let mut base = managed_envelope(&object(), context);
            base["event_id"] = json!(format!(
                "{}:delta:{}",
                string(id),
                string(coalesce(context.get("seq"), Some(&json!("unsequenced"))))
            ));
            let mut data = object();
            present(&mut data, "message_id", id);
            copy(&mut data, "text", &delta["content"], "text");
            copy(&mut data, "content", delta, "content");
            data["adapter_meta"] = json!({"managed_event_type":"event_delta"});
            copy(&mut data["adapter_meta"], "delta_type", delta, "type");
            copy(&mut data["adapter_meta"], "index", delta, "index");
            Ok(managed_result(
                canonical(base, "agent.message_chunk", data)?,
                "exact",
                json!([]),
            ))
        }
        _ => decode_managed_session_event(event, context),
    }
}
fn openai_canonical(
    context: &Value,
    id: Value,
    kind: &str,
    data: Value,
    turn: Option<&Value>,
    time: Option<Value>,
) -> Result<Value> {
    canonical(
        envelope(
            context,
            id,
            json!({"kind":"harness","harness":"openai-agents"}),
            Some(time.unwrap_or_else(|| now(context))),
            turn,
        ),
        kind,
        data,
    )
}
fn openai_vendor(
    context: &Value,
    id: Value,
    name: Value,
    data: Value,
    turn: Option<&Value>,
) -> Result<Value> {
    vendor(
        envelope(
            context,
            id,
            json!({"kind":"harness","harness":"openai-agents"}),
            Some(now(context)),
            turn,
        ),
        "openai-agents",
        "agents",
        name,
        data,
        None,
    )
}
pub fn decode_openai_agents_item(item: &Value, context: &Value) -> Result<Value> {
    let fallback = json!(format!("{}:user", string(item.get("turn_id"))));
    let id = coalesce(item.get("id"), Some(&fallback)).unwrap();
    let kind = item["type"].as_str().context("OpenAI item type missing")?;
    let mut data = object();
    let turn = item.get("turn_id");
    match kind {
        "message" => {
            data["message_id"] = id.clone();
            data["text"] = json!(content_text(&item["content"], "", false));
            copy(&mut data, "content", item, "content");
            openai_canonical(
                context,
                json!(format!(
                    "item:{}:{}",
                    string(Some(id)),
                    string(item.get("status"))
                )),
                if item["role"] == "user" {
                    "user.message"
                } else {
                    "agent.message"
                },
                data,
                turn,
                None,
            )
        }
        "reasoning" => {
            data["message_id"] = id.clone();
            data["text"] = json!(content_text(&item["summary"], "", false));
            openai_canonical(
                context,
                json!(format!("item:{}", string(Some(id)))),
                "agent.thinking",
                data,
                turn,
                None,
            )
        }
        "function_call_output" => {
            copy(&mut data, "tool_call_id", item, "call_id");
            copy(&mut data, "raw_output", item, "output");
            copy(&mut data, "error", item, "error");
            openai_canonical(
                context,
                json!(format!("item:{}", string(Some(id)))),
                if item["status"] == "failed" {
                    "tool.failed"
                } else {
                    "tool.completed"
                },
                data,
                turn,
                None,
            )
        }
        _ if item.get("status").is_some()
            && (kind.ends_with("_call") || kind == "command_execution") =>
        {
            present(
                &mut data,
                "tool_call_id",
                coalesce(item.get("call_id"), Some(id)),
            );
            let name = coalesce(item.get("name"), item.get("type"));
            present(&mut data, "tool_name", name);
            present(&mut data, "title", name);
            present(
                &mut data,
                "raw_input",
                coalesce(
                    item.get("arguments"),
                    coalesce(item.get("command"), Some(item)),
                ),
            );
            copy(&mut data, "raw_output", item, "output");
            copy(&mut data, "error", item, "error");
            openai_canonical(
                context,
                json!(format!(
                    "item:{}:{}",
                    string(Some(id)),
                    string(item.get("status"))
                )),
                if item["status"] == "failed" {
                    "tool.failed"
                } else if item["status"] == "completed" {
                    "tool.completed"
                } else {
                    "tool.started"
                },
                data,
                turn,
                None,
            )
        }
        _ => openai_vendor(
            context,
            json!(format!("item:{}", string(Some(id)))),
            json!(kind),
            item.clone(),
            turn,
        ),
    }
}
pub fn decode_openai_agents_turn(turn: &Value, context: &Value) -> Result<Value> {
    let kind = match turn["status"].as_str() {
        Some("completed") => "turn.completed",
        Some("failed") => "turn.failed",
        Some("cancelled") => "turn.cancelled",
        Some("queued") => "turn.queued",
        Some("in_progress" | "waiting") => "session.running",
        _ => "",
    };
    let mut data = object();
    copy(&mut data, "error", turn, "error");
    copy(&mut data, "message", &turn["error"], "message");
    let seconds = coalesce(turn.get("completed_at"), turn.get("created_at"))
        .and_then(Value::as_f64)
        .context("OpenAI turn timestamp missing")?;
    let time = chrono::DateTime::from_timestamp_millis((seconds * 1000.0) as i64)
        .context("OpenAI turn timestamp outside ISO range")?
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let mut event = openai_canonical(
        context,
        json!(format!(
            "turn:{}:{}",
            string(turn.get("id")),
            string(turn.get("status"))
        )),
        kind,
        data,
        turn.get("id"),
        Some(json!(time)),
    )?;
    if kind.is_empty() {
        event.as_object_mut().unwrap().remove("type");
    }
    Ok(event)
}
pub fn decode_openai_agents_pending_actions(session: &Value, context: &Value) -> Result<Value> {
    let actions = coalesce(session.get("required_actions"), Some(&json!([])))
        .cloned()
        .unwrap();
    let calls: Vec<_> = actions
        .as_array()
        .context("OpenAI required_actions must be an array")?
        .iter()
        .filter(|a| a["type"] == "function_call")
        .map(|a| {
            let mut call = json!({"type":"function_call"});
            for key in ["call_id", "name", "arguments", "turn_id"] {
                copy(&mut call, key, a, key)
            }
            call
        })
        .collect();
    let event = openai_vendor(
        context,
        context["eventId"].clone(),
        json!("required_actions"),
        actions,
        None,
    )?;
    Ok(json!({"event":event,"functionCalls":calls}))
}
pub fn decode_openai_agents_stream_event(event: &Value, context: &Value) -> Result<Vec<Value>> {
    if matches!(
        event["type"].as_str(),
        Some("agent.session.turn.item.added" | "agent.session.turn.item.done")
    ) {
        return Ok(vec![decode_openai_agents_item(&event["item"], context)?]);
    }
    if event["type"] == "agent.session.turn.output_text.delta" {
        let mut data = object();
        copy(&mut data, "message_id", event, "item_id");
        copy(&mut data, "text", event, "delta");
        return Ok(vec![openai_canonical(
            context,
            event["event_id"].clone(),
            "agent.message_chunk",
            data,
            event.get("turn_id"),
            None,
        )?]);
    }
    if event.get("turn").is_some() {
        return Ok(vec![decode_openai_agents_turn(&event["turn"], context)?]);
    }
    if let Some(session) = event.get("session") {
        let kind = if session["status"] == "idle" {
            "session.idle"
        } else if session["status"] == "failed" {
            "session.error"
        } else {
            "session.running"
        };
        let mut data = object();
        copy(&mut data, "message", session, "error");
        let first = openai_canonical(context, event["event_id"].clone(), kind, data, None, None)?;
        let mut pending = context.clone();
        pending["eventId"] = json!(format!("{}:required", string(event.get("event_id"))));
        return Ok(vec![
            first,
            decode_openai_agents_pending_actions(session, &pending)?["event"].clone(),
        ]);
    }
    Ok(vec![openai_vendor(
        context,
        event["event_id"].clone(),
        event["type"].clone(),
        event.clone(),
        event.get("turn_id"),
    )?])
}
fn cursor_meta(name: &str, id: Option<&str>) -> Value {
    let mut meta = json!({"cursor_event":name});
    if let Some(id) = id {
        meta["sse_id"] = json!(id)
    }
    meta
}
fn cursor_canonical(context: &Value, id: String, kind: &str, data: Value) -> Result<Value> {
    canonical(
        envelope(
            context,
            json!(id),
            json!({"kind":"harness","harness":"cursor-cloud"}),
            Some(now(context)),
            context.get("turnId"),
        ),
        kind,
        data,
    )
}
fn cursor_vendor(
    context: &Value,
    event_id: String,
    name: &str,
    payload: &Value,
    id: Option<&str>,
) -> Result<Value> {
    let mut data = json!({"payload":payload});
    if let Some(id) = id {
        data["sse_id"] = json!(id)
    }
    let mut correlation = object();
    copy(&mut correlation, "session_id", context, "sessionId");
    copy(&mut correlation, "turn_id", context, "turnId");
    vendor(
        envelope(
            context,
            json!(event_id),
            json!({"kind":"harness","harness":"cursor-cloud"}),
            Some(now(context)),
            context.get("turnId"),
        ),
        "cursor-cloud",
        "runs",
        json!(name),
        data,
        Some(correlation),
    )
}
pub fn decode_cursor_cloud_run_stream_event(event: &Value, context: &Value) -> Result<Vec<Value>> {
    let id = event["id"].as_str().filter(|s| !s.is_empty());
    let name = event["event"].as_str().unwrap_or_default();
    let body = &event["data"];
    let turn = string(context.get("turnId"));
    let fallback = |name: &str| format!("{name}:{}", id.unwrap_or(&turn));
    let one = match name {
        "heartbeat" | "done" => return Ok(vec![]),
        "status" => {
            let status = body["status"].as_str().unwrap_or_default();
            let mut event_id = format!("status:{turn}");
            if !status.is_empty() {
                event_id += &format!(":{status}")
            }
            if let Some(id) = id {
                event_id += &format!(":{id}")
            }
            if status == "CREATING" || status == "RUNNING" {
                let mut meta = cursor_meta(name, id);
                meta["run_status"] = json!(status);
                if body["runId"].is_string() {
                    copy(&mut meta, "run_id", body, "runId")
                }
                cursor_canonical(
                    context,
                    event_id,
                    if status == "CREATING" {
                        "turn.queued"
                    } else {
                        "turn.started"
                    },
                    json!({"adapter_meta":meta}),
                )?
            } else {
                cursor_vendor(context, event_id, name, body, id)?
            }
        }
        "assistant" | "thinking" => {
            if body["text"].is_string() {
                let mut meta = cursor_meta(name, id);
                if name == "thinking" {
                    meta["text_role"] = json!("delta");
                }
                cursor_canonical(
                    context,
                    fallback(name),
                    if name == "assistant" {
                        "agent.message_chunk"
                    } else {
                        "agent.thinking"
                    },
                    json!({"message_id":format!("{turn}:{name}"),"text":body["text"],"adapter_meta":meta}),
                )?
            } else {
                cursor_vendor(context, fallback(name), name, body, id)?
            }
        }
        "tool_call" => {
            let call = body["callId"].as_str().unwrap_or_default();
            let tool = body["name"].as_str().unwrap_or_default();
            let status = body["status"].as_str();
            if call.is_empty()
                || tool.is_empty()
                || !matches!(status, Some("running" | "completed"))
            {
                cursor_vendor(
                    context,
                    id.map(|s| format!("tool_call:{s}")).unwrap_or_else(|| {
                        format!("tool_call:{turn}:{}", status.unwrap_or("unknown"))
                    }),
                    name,
                    body,
                    id,
                )?
            } else {
                let status = status.unwrap();
                let mut data = json!({"tool_call_id":call,"tool_name":tool,"title":tool,"status":if status=="running"{"in_progress"}else{"completed"},"adapter_meta":cursor_meta(name,id)});
                copy(&mut data, "raw_input", body, "args");
                copy(&mut data, "raw_output", body, "result");
                copy(&mut data["adapter_meta"], "truncated", body, "truncated");
                cursor_canonical(
                    context,
                    id.map(|id| format!("tool_call:{id}"))
                        .unwrap_or_else(|| format!("tool_call:{call}:{status}")),
                    if status == "running" {
                        "tool.started"
                    } else {
                        "tool.completed"
                    },
                    data,
                )?
            }
        }
        "result" => {
            let status = body["status"].as_str().unwrap_or_default();
            let kind = match status {
                "FINISHED" => "turn.completed",
                "ERROR" | "EXPIRED" => "turn.failed",
                "CANCELLED" => "turn.cancelled",
                _ => "",
            };
            if kind.is_empty() {
                cursor_vendor(context, fallback(name), name, body, id)?
            } else {
                let event_id = id
                    .map(|id| format!("result:{id}"))
                    .unwrap_or_else(|| format!("result:{turn}:{status}"));
                let mut meta = cursor_meta(name, id);
                for key in ["text", "runId"] {
                    if body[key].is_string() {
                        copy(
                            &mut meta,
                            if key == "runId" { "run_id" } else { key },
                            body,
                            key,
                        )
                    }
                }
                if body["durationMs"].is_number() {
                    copy(&mut meta, "durationMs", body, "durationMs")
                }
                let first = cursor_canonical(
                    context,
                    event_id.clone(),
                    kind,
                    json!({"stop_reason":status,"adapter_meta":meta}),
                )?;
                let mut events = vec![first];
                if let Some(git) = body.get("git").filter(|v| !v.is_null()) {
                    events.push(cursor_vendor(
                        context,
                        format!("{event_id}:git"),
                        "git",
                        git,
                        id,
                    )?)
                }
                return Ok(events);
            }
        }
        "interaction_update" => {
            let message = &body["userMessage"];
            if body["type"] == "user-message-appended"
                && message.is_object()
                && message["text"].is_string()
            {
                let mut meta = cursor_meta(name, id);
                meta["interaction_type"] = json!("user-message-appended");
                meta["user_message"] = message.clone();
                cursor_canonical(
                    context,
                    fallback("user"),
                    "user.message",
                    json!({"message_id":id.map(|id|format!("{turn}:user:{id}")).unwrap_or_else(||format!("{turn}:user")),"text":message["text"],"adapter_meta":meta}),
                )?
            } else {
                cursor_vendor(context, fallback(name), name, body, id)?
            }
        }
        "error" => {
            if body["code"] == "stream_unavailable"
                || !body["code"].is_string()
                || !body["message"].is_string()
            {
                cursor_vendor(context, fallback(name), name, body, id)?
            } else {
                cursor_canonical(
                    context,
                    fallback(name),
                    "session.error",
                    json!({"code":body["code"],"message":body["message"],"adapter_meta":cursor_meta(name,id)}),
                )?
            }
        }
        _ => {
            let event_id = id.map(|id| format!("{name}:{id}")).unwrap_or_else(|| {
                format!("{}:{turn}", if name.is_empty() { "unknown" } else { name })
            });
            let name = if name.is_empty() { "unknown" } else { name };
            cursor_vendor(context, event_id, name, body, id)?
        }
    };
    Ok(vec![one])
}
mod acp_codec;
pub use acp_codec::{
    decode_acp_agent_notification, decode_acp_agent_request, decode_acp_agent_response,
    decode_acp_client_response, decode_acp_session_notification, decode_acp_session_update,
    encode_acp_input,
};
