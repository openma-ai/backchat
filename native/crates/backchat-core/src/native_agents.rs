//! Native child attribution, ported from native-agent-events.ts and dsh-native-agent-events.ts.
//! A provider must supply native metadata; names alone never establish a Codex child.
use serde_json::{Value, json};
fn json_number(n: f64) -> Value {
    if n.fract() == 0. && n >= i64::MIN as f64 && n <= i64::MAX as f64 {
        json!(n as i64)
    } else {
        json!(n)
    }
}
fn object(v: &Value) -> Value {
    if v.is_object() {
        v.clone()
    } else if let Some(s) = v.as_str().filter(|s| s.trim().starts_with('{')) {
        serde_json::from_str(s)
            .ok()
            .filter(Value::is_object)
            .unwrap_or(json!({}))
    } else {
        json!({})
    }
}
fn text(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(str::to_string)
}
fn first(values: &[&Value]) -> Option<String> {
    values.iter().find_map(|v| text(v))
}
fn string(v: &Value) -> Option<String> {
    if v.is_null() {
        None
    } else if let Some(s) = v.as_str() {
        Some(s.into())
    } else {
        Some(v.to_string())
    }
}
fn result(v: &Value) -> Option<String> {
    if let Some(a) = v.as_array() {
        let s = a
            .iter()
            .filter_map(|v| v["text"].as_str().or(v["content"].as_str()))
            .collect::<String>();
        (!s.is_empty()).then_some(s)
    } else {
        string(v)
    }
}
fn array(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(text)
        .collect()
}
fn set(v: &mut Value, k: &str, x: Option<String>) {
    if let Some(x) = x {
        v[k] = json!(x)
    }
}
fn copy(v: &mut Value, k: &str, x: &Value) {
    if !x.is_null() {
        v[k] = x.clone();
    }
}
fn inner(v: &Value) -> Value {
    let root = object(v);
    let update = object(&root["update"]);
    if update.as_object().is_some_and(|o| !o.is_empty()) {
        return update;
    }
    let item = object(&root["item"]);
    if item.as_object().is_some_and(|o| !o.is_empty()) {
        item
    } else {
        root
    }
}
fn failed(v: &Value) -> bool {
    v == "failed" || v == "error"
}
fn name(v: &Value) -> String {
    text(v)
        .unwrap_or_default()
        .trim()
        .rsplit(['.', '/', ':'])
        .next()
        .unwrap_or("")
        .to_lowercase()
}
fn response(t: &Value) -> Value {
    object(&object(&object(&t["meta"])["claudeCode"])["toolResponse"])
}
fn structured(v: &Value) -> Option<String> {
    let o = object(v);
    first(&[
        &o["agent_id"],
        &o["agentId"],
        &o["child_thread_id"],
        &o["childThreadId"],
    ])
}
fn child_meta(t: &Value) -> Option<String> {
    let m = object(&object(&t["meta"])["claudeCode"]);
    let r = response(t);
    first(&[&r["agentId"], &r["agent_id"], &m["agentId"], &m["agent_id"]])
}
fn asynchronous(t: &Value) -> bool {
    let r = response(t);
    r["isAsync"] == true || r["status"] == "async_launched"
}
fn base(provider: &str, operation: &str, tool: &Value) -> Value {
    let mut v = json!({"provider":provider,"operation":operation});
    copy(&mut v, "toolCallId", &tool["toolCallId"]);
    v
}
fn fallback(provider: &str, t: &Value) -> String {
    format!("{}:{}", provider, t["toolCallId"].as_str().unwrap_or(""))
}
pub fn native_agent_usage(v: &Value) -> Option<Value> {
    let v = object(v);
    let number = |keys: &[&str]| {
        keys.iter()
            .filter_map(|k| v[*k].as_f64())
            .find(|n| n.is_finite() && *n >= 0.)
    };
    let input = number(&["inputTokens", "input_tokens"])?;
    let output = number(&["outputTokens", "output_tokens"])?;
    let read = number(&["cachedReadTokens", "cache_read_input_tokens"]);
    let write = number(&["cachedWriteTokens", "cache_creation_input_tokens"]);
    let total = number(&["totalTokens", "total_tokens"])
        .unwrap_or(input + output + read.unwrap_or(0.) + write.unwrap_or(0.));
    let mut result = json!({"inputTokens":json_number(input),"outputTokens":json_number(output),"totalTokens":json_number(total)});
    if let Some(n) = read {
        result["cachedReadTokens"] = json_number(n)
    }
    if let Some(n) = write {
        result["cachedWriteTokens"] = json_number(n)
    }
    Some(result)
}
fn codex_states(children: Vec<String>, states: &Value) -> Vec<Value> {
    let states = object(states);
    let ids = if children.is_empty() {
        states.as_object().unwrap().keys().cloned().collect()
    } else {
        children
    };
    let fallback = if ids.len() == 1 {
        states
            .as_object()
            .unwrap()
            .values()
            .find(|v| v.is_object())
            .cloned()
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    ids.iter().map(|id|{let c=object(states.get(id).unwrap_or(&fallback));let state=first(&[&c["status"],&c["state"]]).unwrap_or_default();let done=matches!(state.as_str(),"completed"|"shutdown");let fail=matches!(state.as_str(),"failed"|"error"|"errored"|"notFound");let mut v=json!({"provider":"codex","operation":"codex_wait","childId":id,"status":if done{"complete"}else if fail{"error"}else if matches!(state.as_str(),"cancelled"|"canceled"|"interrupted"){"cancelled"}else{"running"}});if done{set(&mut v,"result",string(&c["message"]));}if fail{set(&mut v,"errorMessage",string(&c["message"]));}v}).collect()
}
fn codex_spawn(t: &Value) -> Value {
    let i = object(&t["rawInput"]);
    let o = object(&t["rawOutput"]);
    let ids = array(
        i.get("receiverThreadIds")
            .unwrap_or(&i["receiver_thread_ids"]),
    );
    let mut v = base("codex", "codex_spawn", t);
    v["childId"] = json!(
        first(&[&o["agent_id"], &o["agentId"]])
            .or_else(|| ids.first().cloned())
            .unwrap_or_else(|| fallback("codex", t))
    );
    set(
        &mut v,
        "task",
        first(&[&i["message"], &i["prompt"], &i["task"]]),
    );
    set(
        &mut v,
        "agentType",
        first(&[&i["agent_type"], &i["agentType"]]),
    );
    set(&mut v, "nickname", first(&[&o["nickname"], &o["name"]]));
    if let Some(b) = i["fork_context"].as_bool().or(i["forkContext"].as_bool()) {
        v["forkContext"] = json!(b)
    }
    v["status"] = json!(if failed(&t["status"]) {
        "error"
    } else {
        "running"
    });
    if failed(&t["status"]) {
        set(&mut v, "errorMessage", result(&t["rawOutput"]));
    }
    v
}
fn codex_wait(t: &Value) -> Vec<Value> {
    let i = object(&t["rawInput"]);
    let o = object(&t["rawOutput"]);
    let targets = array(
        i.get("targets")
            .or(i.get("receiverThreadIds"))
            .unwrap_or(&i["receiver_thread_ids"]),
    );
    let states = object(i.get("agentsStates").unwrap_or(&i["agents_states"]));
    if !states.as_object().unwrap().is_empty() {
        return codex_states(targets, &states)
            .into_iter()
            .map(|mut u| {
                copy(&mut u, "toolCallId", &t["toolCallId"]);
                u
            })
            .collect();
    }
    let by = object(&o["status"]);
    let mut ids = targets;
    for id in by.as_object().unwrap().keys() {
        if !ids.contains(id) {
            ids.push(id.clone())
        }
    }
    ids.into_iter()
        .map(|id| {
            let s = object(&by[&id]);
            let complete = string(&s["completed"]);
            let error = string(s.get("failed").unwrap_or(&s["error"]));
            let cancelled = s.get("cancelled").unwrap_or(&s["canceled"]);
            let truthy = cancelled
                .as_bool()
                .unwrap_or(!cancelled.is_null() && cancelled != 0 && cancelled != "");
            let mut v = base("codex", "codex_wait", t);
            v["childId"] = json!(id);
            v["status"] = json!(if error.as_ref().is_some_and(|s| !s.is_empty()) {
                "error"
            } else if truthy {
                "cancelled"
            } else if complete.is_some() {
                "complete"
            } else {
                "running"
            });
            set(&mut v, "result", complete);
            set(&mut v, "errorMessage", error);
            v
        })
        .collect()
}
fn codex_close(t: &Value) -> Value {
    let i = object(&t["rawInput"]);
    let o = object(&t["rawOutput"]);
    let states = object(i.get("agentsStates").unwrap_or(&i["agents_states"]));
    let ids = array(
        i.get("receiverThreadIds")
            .unwrap_or(&i["receiver_thread_ids"]),
    );
    let update = if states.as_object().unwrap().is_empty() {
        Value::Null
    } else {
        codex_states(ids.clone(), &states)
            .into_iter()
            .next()
            .unwrap_or(Value::Null)
    };
    let previous = object(o.get("previous_status").unwrap_or(&o["previousStatus"]));
    let complete = string(&previous["completed"]);
    let error = string(previous.get("failed").unwrap_or(&previous["error"]));
    let mut v = base("codex", "codex_close", t);
    set(
        &mut v,
        "childId",
        first(&[
            &i["target"],
            &i["agent_id"],
            &i["agentId"],
            &update["childId"],
        ])
        .or_else(|| ids.first().cloned()),
    );
    set(
        &mut v,
        "status",
        text(&update["status"]).or_else(|| {
            if error.as_ref().is_some_and(|s| !s.is_empty()) {
                Some("error".into())
            } else if complete.is_some() {
                Some("complete".into())
            } else {
                None
            }
        }),
    );
    set(&mut v, "result", text(&update["result"]).or(complete));
    set(
        &mut v,
        "errorMessage",
        text(&update["errorMessage"]).or(error),
    );
    v["closed"] = json!(true);
    v
}
fn contextual(t: &Value, c: &Value) -> Vec<Value> {
    let operation = c["operation"].as_str().unwrap_or("");
    if operation == "codex_spawn" {
        let mut v = codex_spawn(t);
        copy(&mut v, "toolCallId", &c["toolCallId"]);
        v["childId"] = json!(structured(&t["rawOutput"]).or_else(|| text(&c["childId"])));
        return vec![v];
    }
    if operation == "codex_wait" {
        let mut updates = codex_wait(t);
        if updates.is_empty() {
            updates.push(json!({"provider":c["provider"],"operation":c["operation"],"toolCallId":c["toolCallId"],"childId":c["childId"],"status":"running"}));
        }
        for u in &mut updates {
            copy(u, "toolCallId", &c["toolCallId"]);
        }
        return updates;
    }
    if operation == "codex_close" {
        let mut v = codex_close(t);
        copy(&mut v, "toolCallId", &c["toolCallId"]);
        if v.get("childId").is_none() {
            copy(&mut v, "childId", &c["childId"])
        }
        return vec![v];
    }
    let mut v = base(c["provider"].as_str().unwrap_or(""), operation, c);
    set(
        &mut v,
        "childId",
        child_meta(t)
            .or_else(|| structured(&t["rawOutput"]))
            .or_else(|| text(&c["childId"])),
    );
    let is_failed = failed(&t["status"]);
    v["status"] = json!(if is_failed {
        "error"
    } else if c["provider"] == "claude" && asynchronous(t) {
        "running"
    } else if t["status"] == "completed" {
        "complete"
    } else {
        "running"
    });
    set(
        &mut v,
        if is_failed { "errorMessage" } else { "result" },
        result(&t["rawOutput"]),
    );
    vec![v]
}
pub fn detect_codex_native_agent_tool_event(t: &Value, c: Option<&Value>) -> Vec<Value> {
    let c = c.unwrap_or(&Value::Null);
    if text(&t["parentToolUseId"]).is_some() && c["provider"] == "codex" {
        return vec![child_tool(t, c)];
    }
    let sub = object(&object(&object(&t["meta"])["codex"])["subagent"]);
    if let (Some(id), Some(activity)) = (text(&sub["threadId"]), text(&sub["activity"])) {
        if matches!(activity.as_str(), "started" | "interacted" | "interrupted") {
            let mut v = base(
                "codex",
                if activity == "started" {
                    "codex_spawn"
                } else {
                    "codex_wait"
                },
                t,
            );
            v["childId"] = json!(id);
            set(&mut v, "task", text(&sub["path"]));
            set(
                &mut v,
                "nickname",
                text(&sub["path"]).and_then(|s| {
                    s.split('/')
                        .filter(|s| !s.is_empty())
                        .last()
                        .map(str::to_string)
                }),
            );
            v["status"] = json!(if activity == "interrupted" && t["status"] == "completed" {
                "cancelled"
            } else {
                "running"
            });
            return vec![v];
        }
    }
    let collab = object(&object(&object(&t["meta"])["codex"])["collaboration"]);
    let targets = array(&collab["receiverThreadIds"]);
    if let Some(tool) = text(&collab["tool"]).filter(|_| !targets.is_empty()) {
        let mut t = t.clone();
        let mut input = object(&t["rawInput"]);
        input["receiverThreadIds"] = json!(targets);
        t["rawInput"] = input;
        let out = match tool.as_str() {
            "spawnAgent" => {
                let mut v = codex_spawn(&t);
                let state = codex_states(targets, &t["rawInput"]["agentsStates"])
                    .into_iter()
                    .next()
                    .unwrap_or(Value::Null);
                copy(&mut v, "status", &state["status"]);
                copy(&mut v, "result", &state["result"]);
                copy(&mut v, "errorMessage", &state["errorMessage"]);
                vec![v]
            }
            "sendInput" | "resumeAgent" | "wait" => codex_wait(&t),
            "closeAgent" => vec![codex_close(&t)],
            _ => vec![],
        };
        if !out.is_empty() {
            return out;
        }
    }
    if c["provider"] == "codex" {
        contextual(t, c)
    } else {
        vec![]
    }
}
fn child_tool(t: &Value, c: &Value) -> Value {
    let mut v = json!({"provider":c["provider"],"toolCallId":c["toolCallId"],"childId":c["childId"],"childToolCallId":t["toolCallId"]});
    copy(&mut v, "operation", &c["operation"]);
    set(
        &mut v,
        "childToolName",
        first(&[&t["toolName"], &t["title"]]),
    );
    v
}
pub fn detect_claude_code_native_agent_tool_event(t: &Value, c: Option<&Value>) -> Vec<Value> {
    let c = c.unwrap_or(&Value::Null);
    if text(&t["parentToolUseId"]).is_some() && c["provider"] == "claude" {
        return vec![child_tool(t, c)];
    }
    let meta = object(&object(&t["meta"])["claudeCode"]);
    let tool_name = name(
        meta.get("toolName")
            .or(t.get("toolName"))
            .unwrap_or(&t["title"]),
    );
    if !matches!(tool_name.as_str(), "task" | "agent") && c["provider"] != "claude" {
        return vec![];
    }
    let r = response(t);
    let child = child_meta(t)
        .or_else(|| text(&c["childId"]))
        .unwrap_or_else(|| fallback("claude", t));
    let retry = object(&r["subagentRetry"]);
    let elapsed = r["elapsedTimeSeconds"]
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.);
    let sub_type = text(&r["subagentType"]);
    if r["status"] != "completed"
        && !asynchronous(t)
        && (!retry.as_object().unwrap().is_empty() || elapsed.is_some() || sub_type.is_some())
    {
        let mut v = base("claude", "claude_agent", t);
        v["childId"] = json!(child);
        let mut progress = json!({"kind":if retry.as_object().unwrap().is_empty(){"subagent_progress"}else{"subagent_retry"}});
        if let Some(n) = elapsed {
            progress["elapsedTimeSeconds"] = json_number(n)
        }
        set(&mut progress, "subagentType", sub_type);
        if !retry.as_object().unwrap().is_empty() {
            progress["retry"] = retry
        }
        v["progress"] = progress;
        return vec![v];
    }
    let i = object(&t["rawInput"]);
    let async_launch = asynchronous(t) || c["asyncLaunched"] == true;
    let fail = !async_launch && failed(&t["status"]);
    let non_execution = text(&meta["nonExecutionKind"]);
    let cancelled = fail && non_execution.is_some();
    let complete = r["status"] == "completed" || (!async_launch && t["status"] == "completed");
    let mut v = base("claude", "claude_agent", t);
    if async_launch {
        v["asyncLaunched"] = json!(true)
    }
    v["childId"] = json!(child);
    set(
        &mut v,
        "task",
        first(&[
            &i["description"],
            &i["activeForm"],
            &i["prompt"],
            &i["message"],
            &r["description"],
            &r["prompt"],
            &c["task"],
        ])
        .or_else(|| Some(if tool_name == "task" { "task" } else { "agent" }.into())),
    );
    set(
        &mut v,
        "agentType",
        first(&[
            &i["subagent_type"],
            &i["agent_type"],
            &i["agentType"],
            &r["agentType"],
            &r["agent_type"],
            &c["agentType"],
        ]),
    );
    v["status"] = json!(if cancelled {
        "cancelled"
    } else if fail {
        "error"
    } else if complete {
        "complete"
    } else {
        "running"
    });
    if complete {
        set(
            &mut v,
            "result",
            result(&r["content"]).or_else(|| result(&t["rawOutput"])),
        )
    }
    if fail {
        set(
            &mut v,
            "errorMessage",
            text(&meta["userFeedback"]).or_else(|| result(&t["rawOutput"])),
        )
    }
    if cancelled {
        set(&mut v, "reason", non_execution)
    }
    let mut usage = object(&r["usage"]);
    if let Some(total) = r.get("totalTokens") {
        usage["totalTokens"] = total.clone()
    }
    if let Some(usage) = native_agent_usage(&usage) {
        let mut u = base("claude", "claude_agent", t);
        copy(&mut u, "childId", &v["childId"]);
        u["usage"] = usage;
        vec![v, u]
    } else {
        vec![v]
    }
}
pub fn detect_native_agent_tool_event(t: &Value, c: Option<&Value>) -> Vec<Value> {
    match c.and_then(|c| c["provider"].as_str()) {
        Some("codex") => detect_codex_native_agent_tool_event(t, c),
        Some("claude") => detect_claude_code_native_agent_tool_event(t, c),
        _ => {
            let codex = detect_codex_native_agent_tool_event(t, None);
            if codex.is_empty() {
                detect_claude_code_native_agent_tool_event(t, None)
            } else {
                codex
            }
        }
    }
}
pub fn detect_native_agent_raw_event(v: &Value) -> Vec<Value> {
    let i = inner(v);
    if i["type"] != "collab_tool_call" {
        return vec![];
    }
    let ids = array(&i["receiver_thread_ids"]);
    match name(&i["tool"]).as_str(){"spawn_agent"=>ids.into_iter().map(|id|{let mut v=json!({"provider":"codex","operation":"codex_spawn","childId":id,"status":"running"});set(&mut v,"task",text(&i["prompt"]));v}).collect(),"wait"|"wait_agent"=>codex_states(ids,&i["agents_states"]),"close_agent"=>ids.into_iter().map(|id|json!({"provider":"codex","operation":"codex_close","childId":id,"status":"complete","closed":true})).collect(),_=>vec![]}
}
pub fn decode_native_agent_transcript(v: &Value, parent: &str, provider: &str) -> Vec<Value> {
    let i = inner(v);
    let kind = first(&[&i["sessionUpdate"], &i["type"]]).unwrap_or_default();
    let mut out = json!({"provider":provider,"parentToolUseId":parent,"payload":v});
    if matches!(kind.as_str(), "agent_message_chunk" | "agent_thought_chunk") {
        let content = object(&i["content"]);
        let text = first(&[&content["text"], &i["text"], &i["delta"], &i["content"]]);
        set(
            &mut out,
            "messageId",
            first(&[&i["messageId"], &i["message_id"]]),
        );
        if let Some(text) = text {
            out["kind"] = json!(if kind == "agent_thought_chunk" {
                "thought"
            } else {
                "text"
            });
            out["text"] = json!(text);
        } else if i["content"].is_object() || i["content"].is_array() {
            out["kind"] = json!("content");
            out["content"] = i["content"].clone();
            out["contentChannel"] = json!(if kind == "agent_thought_chunk" {
                "thought"
            } else {
                "message"
            });
        } else {
            return vec![];
        }
    } else if matches!(kind.as_str(), "tool_call" | "tool_call_update") {
        let Some(id) = first(&[&i["toolCallId"], &i["tool_call_id"], &i["id"]]) else {
            return vec![];
        };
        out["kind"] = json!("tool");
        out["toolCallId"] = json!(id);
        set(
            &mut out,
            "toolName",
            first(&[
                &object(&object(&i["_meta"])["claudeCode"])["toolName"],
                &i["toolName"],
                &i["tool_name"],
                &i["title"],
            ]),
        );
    } else if kind == "usage_update" {
        let Some(usage) = native_agent_usage(i.get("usage").unwrap_or(&i["_usage"])) else {
            return vec![];
        };
        out["kind"] = json!("usage");
        out["usage"] = usage;
    } else {
        return vec![];
    }
    vec![out]
}
pub fn detect_claude_code_native_agent_transcript(v: &Value) -> Vec<Value> {
    let i = inner(v);
    let Some(parent) = first(&[
        &object(&object(&i["_meta"])["claudeCode"])["parentToolUseId"],
        &i["parentToolUseId"],
        &i["parent_tool_use_id"],
    ]) else {
        return vec![];
    };
    decode_native_agent_transcript(v, &parent, "claude")
}
pub fn dsh_native_agent_updates(v: &Value) -> Vec<Value> {
    let i = inner(v);
    let d = object(&object(&i["_meta"])["dsh"]);
    if i["sessionUpdate"] != "session_info_update" || d["event"] != "subagent/lifecycle" {
        return vec![];
    }
    let child = object(&d["subagent"]);
    let (Some(id), Some(run), Some(_)) = (
        text(&child["childSessionId"]),
        text(&child["runId"]),
        text(&child["provider"]),
    ) else {
        return vec![];
    };
    let mut v = json!({"provider":"dsh","operation":"subagent_spawn","toolCallId":format!("subagent:{run}"),"childId":id});
    if child["state"] == "started" {
        v["status"] = json!("running");
    } else if child["state"] == "finished" {
        let reason = text(&child["stopReason"]);
        v["status"] = json!(match reason.as_deref() {
            Some("completed") => "complete",
            Some("error") => "error",
            Some("aborted") => "cancelled",
            _ => "unknown",
        });
        set(&mut v, "reason", reason);
    } else {
        return vec![];
    }
    vec![v]
}
pub fn dsh_native_agent_transcript(v: &Value) -> Vec<Value> {
    let i = inner(v);
    let child = object(&object(&object(&i["_meta"])["dsh"])["subagent"]);
    let (Some(id), Some(parent), Some(_)) = (
        text(&child["childSessionId"]),
        text(&child["parentToolCallId"]),
        text(&child["provider"]),
    ) else {
        return vec![];
    };
    decode_native_agent_transcript(v, &parent, "dsh")
        .into_iter()
        .map(|mut v| {
            v["childId"] = json!(id);
            v
        })
        .collect()
}
