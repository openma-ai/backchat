//! Exact remote-task transcript projection from renderer/lib/openma-task-projection.ts.
//! Full provider messages replace matching streaming segments; connection status never ends a turn.
use crate::openma_actions::{pending_actions, runtime_permission};
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}
fn string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        Value::Object(_) => "[object Object]".into(),
        Value::Array(a) => a.iter().map(string).collect::<Vec<_>>().join(","),
        _ => v.to_string(),
    }
}
fn optional<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|v| !v.is_null())
}
fn key(v: &Value, key: &str) -> String {
    v.get(key).map(string).unwrap_or("undefined".into())
}
fn copy(out: &mut Value, name: &str, from: &Value, field: &str) {
    if let Some(v) = from.get(field) {
        out[name] = v.clone()
    }
}
fn remove(v: &mut Value, key: &str) {
    v.as_object_mut().unwrap().remove(key);
}
fn date(v: &Value) -> Option<i64> {
    let s = v.as_str()?;
    chrono::DateTime::parse_from_rfc3339(s)
        .map(|d| d.timestamp_millis())
        .ok()
        .or_else(|| {
            chrono::DateTime::parse_from_rfc2822(s)
                .map(|d| d.timestamp_millis())
                .ok()
        })
        .or_else(|| {
            chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .ok()
                .map(|d| d.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp_millis())
        })
}
fn event_time(e: &Value, fallback: i64) -> i64 {
    date(
        optional(e, "processed_at")
            .or_else(|| optional(e, "created_at"))
            .unwrap_or(&Value::Null),
    )
    .unwrap_or(fallback)
}
pub fn openma_text(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.into();
    }
    arr(v)
        .iter()
        .map(|b| match b["type"].as_str() {
            Some("text") => optional(b, "text").map(string).unwrap_or_default(),
            Some("thinking") => optional(b, "thinking").map(string).unwrap_or_default(),
            _ => String::new(),
        })
        .collect()
}
fn operation_id(e: &Value) -> Option<&str> {
    e["metadata"]["backchat.operation_id"].as_str()
}
fn make_turn(task: &Value, key: &str, prompt: &str, time: i64) -> Value {
    json!({"id":format!("{}:{key}",task["id"].as_str().unwrap_or("")),"sessionId":task["id"],"promptText":prompt,"events":[],"assistantText":"","thoughtText":"","status":"running","startedAt":time})
}
fn ensure_current(
    current: &mut Option<usize>,
    turns: &mut Vec<Value>,
    task: &Value,
    key: &str,
    time: i64,
) -> usize {
    if let Some(i) = current {
        *i
    } else {
        let i = turns.len();
        turns.push(make_turn(task, key, "", time));
        *current = Some(i);
        i
    }
}
fn push_payload(turn: &mut Value, payload: Value, time: i64) {
    turn["events"]
        .as_array_mut()
        .unwrap()
        .push(json!({"payload":payload,"receivedAt":time}));
}
pub fn project_openma_task(snapshot: &Value) -> Result<Value> {
    if optional(&snapshot["task"], "provider")
        .is_some_and(|v| v.as_str().is_none_or(|s| !s.is_empty()))
    {
        return project_direct(snapshot);
    }
    project_cloud(snapshot)
}
fn project_cloud(snapshot: &Value) -> Result<Value> {
    let task = &snapshot["task"];
    let events = arr(&snapshot["events"]);
    let operations = arr(&snapshot["operations"]);
    let created = task["createdAt"].as_i64().unwrap_or(0);
    let mut turns: Vec<Value> = vec![];
    let mut current: Option<usize> = None;
    let mut message_keys: HashMap<(usize, &str), Option<Value>> = HashMap::new();
    let mut errors: HashMap<usize, String> = HashMap::new();
    let mut seen = HashSet::new();
    let committed: HashSet<String> = events
        .iter()
        .filter(|e| matches!(e["type"].as_str(), Some("agent.message" | "agent.thinking")))
        .filter_map(|e| optional(e, "message_id").or_else(|| optional(e, "thinking_id")))
        .filter(|v| v.as_str().is_none_or(|s| !s.is_empty()))
        .map(Value::to_string)
        .collect();
    for e in events {
        let time = event_time(e, created);
        let kind = e["type"].as_str().unwrap_or("");
        if kind == "user.message" {
            if let Some(op) = operation_id(e) {
                seen.insert(op.to_owned());
            }
            if let Some(i) = current {
                if turns[i]["status"] == "running" {
                    turns[i]["status"] = json!("unknown");
                }
            }
            let id = operation_id(e)
                .map(str::to_owned)
                .or_else(|| optional(e, "id").map(string))
                .unwrap_or_else(|| key(e, "seq"));
            current = Some(turns.len());
            turns.push(make_turn(task, &id, &openma_text(&e["content"]), time));
            continue;
        }
        if kind == "session.error" {
            let i = ensure_current(
                &mut current,
                &mut turns,
                task,
                optional(e, "id").and_then(Value::as_str).unwrap_or("error"),
                time,
            );
            let message = e["error"]["message"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Cloud execution failed.");
            errors.insert(i, message.into());
            if matches!(
                e["error"]["retry_status"]["type"].as_str(),
                Some("exhausted" | "terminal")
            ) {
                turns[i]["status"] = json!("error");
                turns[i]["errorMessage"] = json!(message);
                turns[i]["endedAt"] = json!(time);
            }
            continue;
        }
        if matches!(kind, "session.status_idle" | "session.status_terminated") {
            if let Some(i) = current {
                let reason = e["stop_reason"].get("type");
                if reason != Some(&json!("requires_action")) {
                    if reason == Some(&json!("retries_exhausted")) || turns[i]["status"] == "error"
                    {
                        turns[i]["status"] = json!("error");
                        if optional(&turns[i], "errorMessage").is_none() {
                            turns[i]["errorMessage"] = json!(
                                errors
                                    .get(&i)
                                    .map(String::as_str)
                                    .unwrap_or("Cloud execution failed after exhausting retries.")
                            );
                        }
                    } else {
                        turns[i]["status"] = json!(if kind == "session.status_terminated" {
                            "cancelled"
                        } else {
                            "complete"
                        });
                        remove(&mut turns[i], "errorMessage");
                    }
                    if let Some(reason) = reason {
                        turns[i]["stopReason"] = reason.clone()
                    } else {
                        remove(&mut turns[i], "stopReason")
                    }
                    turns[i]["endedAt"] = json!(time);
                }
            }
            continue;
        }
        let mut payload = None;
        let mut text = String::new();
        let mut stream_kind = None;
        match kind {
            "agent.message" | "agent.thinking" => {
                stream_kind = Some(if kind == "agent.message" {
                    "text"
                } else {
                    "thought"
                });
                text = openma_text(
                    optional(e, "content")
                        .or_else(|| optional(e, "thinking"))
                        .unwrap_or(&Value::Null),
                );
            }
            "agent.message_chunk" | "agent.thinking_chunk" => {
                if optional(e, "message_id")
                    .or_else(|| optional(e, "thinking_id"))
                    .is_some_and(|v| committed.contains(&v.to_string()))
                {
                    continue;
                }
                stream_kind = Some(if kind == "agent.message_chunk" {
                    "text"
                } else {
                    "thought"
                });
                text = e["delta"].as_str().unwrap_or("").into();
            }
            "agent.tool_use" | "agent.custom_tool_use" | "agent.mcp_tool_use" => {
                let mut p = json!({"sessionUpdate":"tool_call","title":optional(e,"name").cloned().unwrap_or(json!("Tool")),"status":"in_progress"});
                copy(&mut p, "toolCallId", e, "id");
                copy(&mut p, "rawInput", e, "input");
                payload = Some(p);
            }
            "agent.tool_result" | "user.custom_tool_result" | "agent.mcp_tool_result" => {
                let mut p = json!({"sessionUpdate":"tool_call_update","status":if e["is_error"].as_bool().unwrap_or(false){"failed"}else{"completed"},"rawOutput":openma_text(&e["content"])});
                if let Some(id) = optional(e, "tool_use_id").or_else(|| e.get("custom_tool_use_id"))
                {
                    p["toolCallId"] = id.clone()
                }
                payload = Some(p);
            }
            _ => {}
        }
        if let Some(kind) = stream_kind.filter(|_| !text.is_empty()) {
            let i = ensure_current(&mut current, &mut turns, task, "history", time);
            let id = optional(e, "message_id")
                .or_else(|| optional(e, "thinking_id"))
                .or_else(|| e.get("id"))
                .cloned();
            let field = if kind == "text" {
                "assistantText"
            } else {
                "thoughtText"
            };
            if turns[i][field].as_str().is_some_and(|s| !s.is_empty())
                && message_keys.get(&(i, kind)).cloned().flatten() != id
            {
                text = format!("\n\n{text}");
            }
            message_keys.insert((i, kind), id.clone());
            let mut p = json!({"type":kind,"text":text});
            if let Some(id) = id {
                p["messageId"] = id
            }
            payload = Some(p);
        }
        if let Some(payload) = payload {
            let i = ensure_current(&mut current, &mut turns, task, "history", time);
            push_payload(&mut turns[i], payload, time);
            if let Some(kind) = stream_kind {
                let field = if kind == "text" {
                    "assistantText"
                } else {
                    "thoughtText"
                };
                let body = turns[i][field].as_str().unwrap_or("");
                turns[i][field] = json!(format!("{body}{text}"));
            }
        }
    }
    let active = turns
        .iter()
        .rev()
        .find(|t| t["status"] == "running")
        .map(|t| t["id"].clone());
    let replied: HashSet<_> = operations
        .iter()
        .filter_map(|o| o["id"].as_str().and_then(|s| s.strip_prefix("response:")))
        .collect();
    let taskid = task["id"].as_str().unwrap_or("");
    let asks:Vec<_>=pending_actions(events).into_iter().filter(|a|!replied.contains(a["id"].as_str().unwrap_or(""))).map(|a|{let e=&a["event"];if let Some(permission)=runtime_permission(e,taskid){return json!({"kind":"permission","ask":permission,"openmaResponse":"runtime_permission"})}let id=&a["id"];let input=optional(e,"input").cloned().unwrap_or(json!({})).to_string();if a["type"]=="confirmation"{json!({"kind":"permission","ask":{"requestId":id,"sessionId":taskid,"toolCall":e,"presentation":{"title":optional(e,"name").map(string).unwrap_or("Tool approval".into()),"reason":input},"options":[{"optionId":"allow","name":"Allow once","kind":"allow_once"},{"optionId":"deny","name":"Deny","kind":"reject_once"}]}})}else{json!({"kind":"elicitation","ask":{"requestId":id,"sessionId":taskid,"mode":"form","message":optional(e,"name").map(string).unwrap_or("Requested result".into()),"fields":[{"type":"text","name":"result","title":"Reply","description":input,"required":true}]}})}}).collect();
    for op in operations {
        if op["event"]["type"] != "user.message" || seen.contains(op["id"].as_str().unwrap_or("")) {
            continue;
        }
        let mut turn = make_turn(
            task,
            op["id"].as_str().unwrap_or(""),
            &openma_text(&op["event"]["content"]),
            op["createdAt"].as_i64().unwrap_or(0),
        );
        turn["status"] = json!(if op["state"] == "uncertain" {
            "unknown"
        } else {
            "queued"
        });
        if op["state"] == "uncertain" {
            turn["errorMessage"] = json!(
                "Delivery is unconfirmed. History will reconcile this message without resending it."
            )
        }
        turns.push(turn);
    }
    for frame in events {
        if frame["type"] != "system.user_message_pending"
            || frame["event"]["type"] != "user.message"
        {
            continue;
        }
        let e = &frame["event"];
        let id = operation_id(e)
            .map(str::to_owned)
            .or_else(|| optional(e, "id").map(string))
            .unwrap_or_else(|| key(frame, "event_id"));
        if turns.iter().any(|t| t["id"] == format!("{taskid}:{id}")) {
            continue;
        }
        let time = frame["enqueued_at"]
            .as_i64()
            .or_else(|| frame["enqueued_at"].as_str().and_then(|s| s.parse().ok()))
            .filter(|n| *n != 0)
            .unwrap_or(task["updatedAt"].as_i64().unwrap_or(0));
        let mut t = make_turn(task, &id, &openma_text(&e["content"]), time);
        t["status"] = json!("queued");
        turns.push(t);
    }
    let mut row = json!({"id":task["id"],"agent_id":task["target"]["agentId"],"cwd":"","acp_session_id":"","label":task["title"],"createdAt":task["createdAt"],"status":match task["status"].as_str(){Some("terminated")=>"disposed",Some("idle")=>"ready",_=>"running"},"openma":task,"executionTarget":task["target"],"remoteConnection":snapshot["connection"],"pendingAsks":asks});
    copy(&mut row, "remoteError", snapshot, "error");
    for name in ["pinnedAt", "archivedAt"] {
        if let Some(v) = optional(task, name) {
            row[name] = v.clone()
        }
    }
    if let Some(active) = active {
        row["activeTurnId"] = active
    }
    Ok(json!({"row":row,"turns":turns}))
}
#[derive(Default)]
struct CanonicalTurn {
    id: String,
    status: String,
    items: Vec<Value>,
    started: Option<Value>,
    ended: Option<Value>,
    error: Option<Value>,
    reason: Option<Value>,
}
fn error_message(e: &Value) -> Option<Value> {
    ["error", "message", "reason"].iter().find_map(|k| {
        e["data"][k]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| json!(s))
    })
}
fn merge_text(old: &str, new: &str) -> String {
    if old.is_empty() {
        return new.into();
    }
    if new.is_empty() || new == old {
        return old.into();
    }
    if new.starts_with(old) {
        return new.into();
    }
    let a: Vec<_> = old.encode_utf16().collect();
    let b: Vec<_> = new.encode_utf16().collect();
    if b.len() >= 8 && a.ends_with(&b) {
        return old.into();
    }
    for n in (8..=a.len().min(b.len())).rev() {
        if a.ends_with(&b[..n]) {
            let mut out = a.clone();
            out.extend_from_slice(&b[n..]);
            return String::from_utf16_lossy(&out);
        }
    }
    format!("{old}{new}")
}
fn upsert_message(turn: &mut CanonicalTurn, e: &Value, kind: &str, role: &str, streaming: bool) {
    let data = &e["data"];
    let id = data["message_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(e["event_id"].as_str().unwrap_or(""));
    let text = data["text"].as_str().unwrap_or("");
    if let Some(last) = turn.items.last_mut() {
        let matches = last["kind"] == kind
            && last["role"] == role
            && (data.get("message_id").is_none()
                || optional(last, "messageId").unwrap_or(&last["id"]) == &data["message_id"]);
        if matches {
            last["text"] = json!(if streaming {
                merge_text(last["text"].as_str().unwrap_or(""), text)
            } else {
                text.into()
            });
            return;
        }
    }
    let mut segment = id.to_string();
    let mut n = 2;
    while turn.items.iter().any(|i| i["id"] == segment) {
        segment = format!("{id}:segment:{n}");
        n += 1
    }
    let mut item = json!({"id":segment,"kind":kind,"role":role,"text":text});
    if segment != id {
        item["messageId"] = json!(id)
    }
    turn.items.push(item);
}
fn replay_turns(session: &str, events: &[Value]) -> Vec<CanonicalTurn> {
    let mut ordered: Vec<_> = events.iter().enumerate().collect();
    ordered.sort_by(|(ia, a), (ib, b)| match (a.get("seq"), b.get("seq")) {
        (None, None) => ia.cmp(ib),
        (None, _) => std::cmp::Ordering::Greater,
        (_, None) => std::cmp::Ordering::Less,
        (Some(a), Some(b)) => a
            .as_f64()
            .unwrap_or(0.)
            .partial_cmp(&b.as_f64().unwrap_or(0.))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(ia.cmp(ib)),
    });
    let mut turns: Vec<CanonicalTurn> = vec![];
    let mut seen = HashSet::new();
    let mut active: Option<usize> = None;
    for (_, e) in ordered {
        if e["session_id"] != session || !seen.insert(key(e, "event_id")) {
            continue;
        }
        let kind = e["type"].as_str().unwrap_or("");
        let index = e["turn_id"].as_str().filter(|s| !s.is_empty()).map(|id| {
            if let Some(i) = turns.iter().position(|t| t.id == id) {
                i
            } else {
                turns.push(CanonicalTurn {
                    id: id.into(),
                    status: "unknown".into(),
                    ..Default::default()
                });
                turns.len() - 1
            }
        });
        match kind {
            "session.running" => {
                if let Some(i) = index {
                    turns[i].status = "running".into();
                    if turns[i].started.is_none() {
                        turns[i].started = e.get("occurred_at").cloned()
                    }
                    active = Some(i)
                }
            }
            "session.idle" => {
                if let Some(i) = index.or(active) {
                    let reason = &e["data"]["stop_reason"];
                    if reason == "end_turn" || reason["type"] == "end_turn" {
                        turns[i].status = "completed".into();
                        turns[i].ended = e.get("occurred_at").cloned();
                    }
                }
                active = None;
            }
            "session.terminated" => active = None,
            "session.error" => {
                if let Some(i) = index.or(active) {
                    turns[i].status = "failed".into();
                    turns[i].error = error_message(e);
                    turns[i].ended = e.get("occurred_at").cloned();
                }
                active = None;
            }
            _ => {}
        }
        let Some(i) = index else { continue };
        let turn = &mut turns[i];
        match kind {
            "turn.queued" => turn.status = "queued".into(),
            "turn.completed" | "turn.failed" | "turn.cancelled" => {
                turn.status = match kind {
                    "turn.completed" => "completed",
                    "turn.failed" => "failed",
                    _ => "cancelled",
                }
                .into();
                turn.ended = e.get("occurred_at").cloned();
                if kind == "turn.failed" {
                    turn.error = error_message(e)
                }
                if kind == "turn.cancelled" {
                    turn.reason = error_message(e)
                }
                if active == Some(i) {
                    active = None
                }
            }
            "user.message" | "user.message_chunk" => {
                if turn.status == "unknown" {
                    turn.status = "queued".into()
                }
                upsert_message(turn, e, "message", "user", kind == "user.message_chunk")
            }
            "agent.message_chunk" => {
                if matches!(turn.status.as_str(), "unknown" | "queued") {
                    turn.status = "running".into()
                }
                upsert_message(turn, e, "message", "assistant", true)
            }
            "agent.message" => upsert_message(turn, e, "message", "assistant", false),
            "agent.thinking" => upsert_message(
                turn,
                e,
                "thinking",
                "assistant",
                e["data"]["text"].as_str().is_some_and(|s| !s.is_empty()),
            ),
            "system.message" => upsert_message(turn, e, "message", "system", false),
            "system.notice" => upsert_message(turn, e, "notice", "system", false),
            "tool.started" | "tool.progress" | "tool.completed" | "tool.failed"
            | "tool.cancelled" => {
                let d = &e["data"];
                if let Some(id) = d["tool_call_id"].as_str().filter(|s| !s.is_empty()) {
                    let index = if let Some(i) = turn
                        .items
                        .iter()
                        .position(|t| t["kind"] == "tool" && t["id"] == id)
                    {
                        i
                    } else {
                        turn.items.push(json!({"id":id,"kind":"tool"}));
                        turn.items.len() - 1
                    };
                    let tool = &mut turn.items[index];
                    tool["status"] = json!(match kind {
                        "tool.completed" => "completed",
                        "tool.failed" => "failed",
                        "tool.cancelled" => "cancelled",
                        _ => "in_progress",
                    });
                    for (to, from) in [
                        ("title", "title"),
                        ("name", "tool_name"),
                        ("rawInput", "raw_input"),
                        ("rawOutput", "raw_output"),
                    ] {
                        copy(tool, to, d, from)
                    }
                }
            }
            _ => {}
        }
    }
    turns
}
fn project_direct(snapshot: &Value) -> Result<Value> {
    let task = &snapshot["task"];
    let canonical: Vec<_> = arr(&snapshot["events"])
        .iter()
        .filter_map(|e| e.get("canonical"))
        .filter(|e| !matches!(e["type"].as_str(), Some("vendor.event" | "raw.event")))
        .cloned()
        .collect();
    let mut turns = vec![];
    for source in replay_turns(task["sessionId"].as_str().unwrap_or(""), &canonical) {
        let time = source
            .started
            .as_ref()
            .and_then(date)
            .filter(|n| *n != 0)
            .unwrap_or(task["createdAt"].as_i64().unwrap_or(0));
        let mut turn = make_turn(task, &source.id, "", time);
        turn["status"] = json!(match source.status.as_str() {
            "completed" => "complete",
            "failed" => "error",
            s => s,
        });
        if let Some(v) = source.error {
            turn["errorMessage"] = v
        }
        if let Some(v) = source.reason {
            turn["stopReason"] = v
        }
        if let Some(v) = source.ended {
            turn["endedAt"] = date(&v).map(|n| json!(n)).unwrap_or(Value::Null)
        }
        for item in source.items {
            if item["kind"] == "tool" {
                let mut p = json!({"sessionUpdate":"tool_call","toolCallId":item["id"],"title":optional(&item,"title").or_else(||optional(&item,"name")).cloned().unwrap_or(json!("Tool")),"status":item["status"]});
                copy(&mut p, "rawInput", &item, "rawInput");
                copy(&mut p, "rawOutput", &item, "rawOutput");
                push_payload(&mut turn, p, time);
            } else if let Some(text) = item["text"].as_str() {
                if item["role"] == "user" {
                    let old = turn["promptText"].as_str().unwrap_or("");
                    turn["promptText"] = json!(format!(
                        "{old}{}{text}",
                        if old.is_empty() { "" } else { "\n" }
                    ));
                } else {
                    let thought = item["kind"] == "thinking";
                    let field = if thought {
                        "thoughtText"
                    } else {
                        "assistantText"
                    };
                    let old = turn[field].as_str().unwrap_or("");
                    turn[field] = json!(format!("{old}{text}"));
                    push_payload(
                        &mut turn,
                        json!({"type":if thought{"thought"}else{"text"},"text":text,"messageId":item["id"]}),
                        time,
                    );
                }
            }
        }
        turns.push(turn);
    }
    let mut cloud = snapshot.clone();
    remove(&mut cloud["task"], "provider");
    cloud["operations"] = json!(
        arr(&snapshot["operations"])
            .iter()
            .filter(|o| o["event"]["type"] != "user.message")
            .cloned()
            .collect::<Vec<_>>()
    );
    cloud["events"] = json!(
        arr(&snapshot["events"])
            .iter()
            .filter_map(|e| if e.get("pendingActions").is_some() {
                Some(e.clone())
            } else if let Some(w) = e.get("wire") {
                Some(w.clone())
            } else if e.get("canonical").is_some() {
                None
            } else {
                Some(e.clone())
            })
            .collect::<Vec<_>>()
    );
    let mut shell = project_cloud(&cloud)?;
    for op in arr(&snapshot["operations"]) {
        if op["event"]["type"] != "user.message" || op["state"] == "accepted" {
            continue;
        }
        let mut turn = make_turn(
            task,
            op["id"].as_str().unwrap_or(""),
            &openma_text(&op["event"]["content"]),
            op["createdAt"].as_i64().unwrap_or(0),
        );
        turn["status"] = json!(if op["state"] == "pending" {
            "queued"
        } else {
            "unknown"
        });
        if op["state"] == "uncertain" {
            turn["errorMessage"] =
                json!("Delivery is unconfirmed. Check remote history before resending.")
        }
        turns.push(turn)
    }
    shell["row"]["openma"] = task.clone();
    if let Some(turn) = turns.iter().rev().find(|t| t["status"] == "running") {
        shell["row"]["activeTurnId"] = turn["id"].clone()
    } else {
        remove(&mut shell["row"], "activeTurnId")
    }
    if task["provider"] == "cursor-cloud" {
        shell["row"]["supportsSteering"] = json!(false);
        let queued:Vec<_>=arr(&snapshot["operations"]).iter().filter(|o|o["state"]=="pending"&&o["event"]["type"]=="user.message").map(|o|json!({"turn_id":o["id"],"text":openma_text(&o["event"]["content"]),"created_at":o["createdAt"]})).collect();
        if !queued.is_empty() {
            shell["row"]["queuedPrompts"] = json!(queued)
        }
    }
    shell["turns"] = json!(turns);
    Ok(shell)
}
