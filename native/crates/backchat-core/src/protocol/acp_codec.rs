//! Canonical ACP mappings pinned to common 0.11.1, including legacy persisted updates.
use super::*;
fn source() -> Value {
    json!({"kind":"harness","harness":"acp","adapter":"acp-events"})
}
fn base(session: &Value, c: &Value, harness: bool) -> Value {
    let mut v = json!({"session_id":session,"source":source()});
    if harness && truthy(&c["harness"]) {
        v["source"]["harness"] = c["harness"].clone();
    }
    copy(&mut v, "event_id", c, "eventId");
    copy(&mut v, "occurred_at", c, "occurredAt");
    optional_truthy(&mut v, "turn_id", c, "turnId");
    optional_truthy(&mut v, "ingested_at", c, "ingestedAt");
    copy(&mut v, "seq", c, "seq");
    v
}
fn exact(base: Value, kind: &str, data: Value) -> Result<Value> {
    Ok(managed_result(
        canonical(base, kind, data)?,
        "exact",
        json!([]),
    ))
}
fn diagnostic(code: &str, message: &str) -> Value {
    json!([{"code":code,"message":message}])
}
fn raw(
    base: Value,
    payload: &Value,
    c: &Value,
    method: &str,
    event_type: Option<&str>,
    reason: &str,
    code: &str,
    message: &str,
) -> Result<Value> {
    let mut data =
        json!({"kind":"raw","source":"acp","method":method,"payload":payload,"reason":reason});
    if let Some(ty) = event_type {
        data["event_type"] = json!(ty);
    }
    present(
        &mut data,
        "received_at",
        coalesce(c.get("ingestedAt"), c.get("occurredAt")),
    );
    Ok(managed_result(
        canonical(base, "raw.event", data)?,
        "unsupported",
        diagnostic(code, message),
    ))
}
fn category(method: &str) -> &str {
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
fn nonempty(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}
fn first<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|k| v.get(*k).filter(|v| !v.is_null()))
}
fn text_field<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| nonempty(&v[*k]))
}
fn meta(data: &mut Value, wire: &Value, object_only: bool) {
    if let Some(v) = wire.get("_meta").filter(|v| {
        if object_only {
            v.is_object()
        } else {
            truthy(v)
        }
    }) {
        data["adapter_meta"] = v.clone();
    }
}
fn phase(v: &Value, direct: bool) -> Option<&str> {
    if direct && matches!(v["phase"].as_str(), Some("commentary" | "final_answer")) {
        return v["phase"].as_str();
    }
    v["_meta"]["codex"]["phase"]
        .as_str()
        .filter(|s| ["commentary", "final_answer"].contains(s))
}
fn parent(v: &Value) -> Option<&str> {
    nonempty(&v["_meta"]["claudeCode"]["parentToolUseId"])
        .or_else(|| text_field(v, &["parentToolUseId", "parent_tool_use_id"]))
}
fn putstr(v: &mut Value, key: &str, text: Option<&str>) {
    if let Some(s) = text {
        v[key] = json!(s)
    }
}
pub fn decode_acp_agent_request(request: &Value, c: &Value) -> Result<Value> {
    let method = request["method"].as_str().unwrap_or("");
    let p = &request["params"];
    let mut b = base(&c["sessionId"], c, false);
    if method == "session/request_permission"
        && (!p["sessionId"].is_string()
            || !p["toolCall"]["toolCallId"].is_string()
            || !p["options"].is_array())
    {
        return raw(
            b,
            request,
            c,
            method,
            None,
            "malformed",
            "acp_callback_malformed",
            "Malformed ACP callback request: session/request_permission",
        );
    };
    if method == "session/request_permission" {
        optional_truthy(&mut b, "work_item_id", &p["toolCall"], "toolCallId");
    }
    let mut data = json!({"callback_id":request["id"],"method":method,"category":category(method)});
    copy(&mut data, "params", request, "params");
    exact(b, "callback.requested", data)
}
pub fn decode_acp_agent_notification(notification: &Value, c: &Value) -> Result<Value> {
    let method = notification["method"].as_str().unwrap_or("");
    let b = base(&c["sessionId"], c, false);
    if method == "session/update" {
        let p = &notification["params"];
        if !p["sessionId"].is_string()
            || !p["update"].is_object()
            || !p["update"]["sessionUpdate"].is_string()
            || p["sessionId"] != c["sessionId"]
        {
            return raw(
                b,
                notification,
                c,
                method,
                None,
                "malformed",
                "acp_session_notification_malformed",
                "Malformed or cross-session ACP session/update notification",
            );
        }
        return decode_acp_session_notification(p, c);
    }
    let mut data = json!({"method":method,"category":category(method)});
    copy(&mut data, "params", notification, "params");
    exact(b, "callback.notification", data)
}
pub fn decode_acp_client_response(response: &Value, c: &Value) -> Result<Value> {
    let method = c["method"].as_str().unwrap_or("");
    let failed = response.get("error").is_some();
    let mut data =
        json!({"callback_id":response["id"],"method":method,"category":category(method)});
    let key = if failed { "error" } else { "result" };
    copy(&mut data, key, response, key);
    exact(
        base(&c["sessionId"], c, false),
        if failed {
            "callback.failed"
        } else {
            "callback.completed"
        },
        data,
    )
}
pub fn decode_acp_agent_response(response: &Value, c: &Value) -> Result<Value> {
    let method = c["method"].as_str().unwrap_or("");
    let b = base(&c["sessionId"], c, false);
    if method != "session/prompt" {
        return Ok(managed_result(
            vendor(b, "acp", "response", json!(method), response.clone(), None)?,
            "exact",
            json!([]),
        ));
    }
    if !truthy(&c["turnId"]) {
        return raw(
            b,
            response,
            c,
            method,
            None,
            "malformed",
            "acp_turn_id_required",
            "ACP session/prompt response requires its adapter-assigned turn id",
        );
    }
    if let Some(error) = response.get("error") {
        return exact(
            b,
            "turn.failed",
            json!({"request_id":response["id"],"error":error}),
        );
    }
    let result = &response["result"];
    let mut data = json!({"request_id":response["id"]});
    copy(&mut data, "stop_reason", result, "stopReason");
    optional_truthy(&mut data, "usage", result, "usage");
    meta(&mut data, result, false);
    exact(
        b,
        if result["stopReason"] == "cancelled" {
            "turn.cancelled"
        } else {
            "turn.completed"
        },
        data,
    )
}
pub fn encode_acp_input(event: &Value, c: &Value) -> Result<Value> {
    let ty = event["type"].as_str().unwrap_or("");
    let data = &event["data"];
    let unsupported = |code, message: &str| json!({"fidelity":"unsupported","diagnostics":diagnostic(code,message)});
    let good = |message| json!({"fidelity":"exact","diagnostics":[],"message":message});
    if ty == "user.interrupt" {
        return Ok(good(
            json!({"method":"session/cancel","params":{"sessionId":event["session_id"]}}),
        ));
    }
    if ty == "user.permission_response" {
        if data.get("callback_id").is_none() {
            return Ok(unsupported(
                "acp_callback_id_required",
                "ACP permission response requires the original JSON-RPC callback id",
            ));
        }
        let outcome = if matches!(data["decision"].as_str(), Some("cancel" | "cancelled")) {
            json!({"outcome":"cancelled"})
        } else {
            if nonempty(&data["option_id"]).is_none() {
                return Ok(unsupported(
                    "acp_permission_option_required",
                    "ACP selected permission response requires an exact option_id",
                ));
            }
            json!({"outcome":"selected","optionId":data["option_id"]})
        };
        return Ok(good(
            json!({"id":data["callback_id"],"result":{"outcome":outcome}}),
        ));
    }
    if ty != "user.message" {
        return Ok(unsupported(
            "acp_input_unsupported",
            &format!("OpenMA event cannot be sent to ACP: {ty}"),
        ));
    }
    if c.get("requestId").is_none() {
        return Ok(unsupported(
            "acp_request_id_required",
            "ACP session/prompt requires an explicit JSON-RPC request id",
        ));
    }
    let content = data["content"].as_array().filter(|a| {
        a.iter().all(|v| match v["type"].as_str() {
            Some("text") => v["text"].is_string(),
            Some("image" | "audio") => v["data"].is_string() && v["mimeType"].is_string(),
            Some("resource_link") => v["name"].is_string() && v["uri"].is_string(),
            Some("resource") => v["resource"].is_object() || v["resource"].is_array(),
            _ => false,
        })
    });
    let mut result = if let Some(content) = content {
        good(
            json!({"id":c["requestId"],"method":"session/prompt","params":{"sessionId":event["session_id"],"prompt":content}}),
        )
    } else if data["text"].is_string() {
        let mut out = good(
            json!({"id":c["requestId"],"method":"session/prompt","params":{"sessionId":event["session_id"],"prompt":[{"type":"text","text":data["text"]}]}}),
        );
        if data.get("content").is_some() {
            out["fidelity"] = json!("lossy");
            out["diagnostics"] = diagnostic(
                "acp_message_content_lossy",
                "Non-ACP content was reduced to its text projection",
            );
        }
        out
    } else {
        unsupported(
            "acp_message_content_unsupported",
            "OpenMA user.message has no ACP-compatible prompt content",
        )
    };
    Ok(result.take())
}
fn plan_entries(entries: &Value, normalized: bool) -> Vec<Value> {
    entries
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| !normalized || e.is_object() || e.is_array())
        .map(|e| {
            let mut out = object();
            if normalized {
                putstr(&mut out, "id", nonempty(&e["id"]));
                out["content"] = json!(e["content"].as_str().unwrap_or(""));
                if matches!(e["priority"].as_str(), Some("high" | "medium" | "low")) {
                    out["priority"] = e["priority"].clone();
                }
                out["status"] = if matches!(
                    e["status"].as_str(),
                    Some("pending" | "in_progress" | "completed" | "cancelled")
                ) {
                    e["status"].clone()
                } else {
                    json!("pending")
                };
            } else {
                for k in ["content", "priority", "status"] {
                    copy(&mut out, k, e, k)
                }
                meta(&mut out, e, false);
            }
            out
        })
        .collect()
}
pub fn decode_acp_session_notification(notification: &Value, c: &Value) -> Result<Value> {
    let u = &notification["update"];
    let ty = u["sessionUpdate"].as_str().unwrap_or("unknown");
    let mut b = base(&notification["sessionId"], c, true);
    let mut data = object();
    let kind = match ty {
        "agent_message_chunk" | "agent_thought_chunk" | "user_message_chunk" => {
            optional_truthy(&mut data, "message_id", u, "messageId");
            if u["content"]["type"] == "text" {
                copy(&mut data, "text", &u["content"], "text");
            }
            copy(&mut data, "content", u, "content");
            meta(&mut data, u, true);
            if ty == "agent_message_chunk" {
                putstr(&mut data, "phase", phase(u, false));
                "agent.message_chunk"
            } else if ty == "user_message_chunk" {
                b["source"] = source();
                b["source"]["kind"] = json!("user");
                "user.message_chunk"
            } else {
                "agent.thinking"
            }
        }
        "tool_call" | "tool_call_update" => {
            copy(&mut b, "work_item_id", u, "toolCallId");
            copy(&mut data, "tool_call_id", u, "toolCallId");
            if ty == "tool_call" {
                copy(&mut data, "title", u, "title");
            } else {
                optional_truthy(&mut data, "title", u, "title");
            }
            for (dest, src) in [
                ("tool_name", "name"),
                ("kind", "kind"),
                ("status", "status"),
                ("content", "content"),
            ] {
                optional_truthy(&mut data, dest, u, src)
            }
            copy(&mut data, "raw_input", u, "rawInput");
            copy(&mut data, "raw_output", u, "rawOutput");
            if let Some(locations) = u["locations"].as_array() {
                data["locations"] = json!(
                    locations
                        .iter()
                        .map(|l| {
                            let mut v = object();
                            copy(&mut v, "path", l, "path");
                            present(&mut v, "line", l.get("line").filter(|v| !v.is_null()));
                            v
                        })
                        .collect::<Vec<_>>()
                );
            }
            meta(&mut data, u, false);
            match u["status"].as_str() {
                Some("completed") => "tool.completed",
                Some("failed") => "tool.failed",
                _ => {
                    if ty == "tool_call" {
                        "tool.started"
                    } else {
                        "tool.progress"
                    }
                }
            }
        }
        "plan" => {
            data = json!({"representation":"items","update_mode":"replace","entries":plan_entries(&u["entries"],false)});
            meta(&mut data, u, false);
            "plan.updated"
        }
        "plan_update" => {
            let p = &u["plan"];
            data = json!({"representation":if p["type"]=="items"{"items"}else if p["type"]=="markdown"{"markdown"}else{"file"},"update_mode":"replace"});
            copy(&mut data, "plan_id", p, "planId");
            if p["type"] == "items" {
                data["entries"] = json!(plan_entries(&p["entries"], false));
            } else {
                let mut doc = object();
                copy(&mut doc, "id", p, "planId");
                if p["type"] == "markdown" {
                    copy(&mut doc, "markdown", p, "content");
                } else {
                    copy(&mut doc, "uri", p, "uri");
                }
                data["document"] = doc;
            }
            meta(&mut data, u, false);
            "plan.updated"
        }
        "plan_removed" => {
            copy(&mut data, "plan_id", u, "planId");
            meta(&mut data, u, false);
            "plan.removed"
        }
        "available_commands_update" => {
            copy(&mut data, "commands", u, "availableCommands");
            meta(&mut data, u, false);
            "command_catalog.updated"
        }
        "usage_update" => {
            let mut usage = object();
            copy(&mut usage, "used", u, "used");
            copy(&mut usage, "size", u, "size");
            optional_truthy(&mut usage, "cost", u, "cost");
            data["usage"] = usage;
            meta(&mut data, u, false);
            "usage.updated"
        }
        "current_mode_update" => {
            data = json!({"capability":"session.mode","value":{}});
            copy(&mut data["value"], "current_mode_id", u, "currentModeId");
            meta(&mut data, u, false);
            "capability.updated"
        }
        "config_option_update" => {
            data = json!({"capability":"session.config_options"});
            copy(&mut data, "value", u, "configOptions");
            meta(&mut data, u, false);
            "capability.updated"
        }
        "session_info_update" => {
            copy(&mut data, "title", u, "title");
            copy(&mut data, "updated_at", u, "updatedAt");
            meta(&mut data, u, false);
            "session.updated"
        }
        _ => {
            return raw(
                b,
                notification,
                c,
                "session/update",
                Some(ty),
                "unsupported",
                "acp_session_update_unsupported",
                &format!("Unsupported ACP session update: {ty}"),
            );
        }
    };
    exact(b, kind, data)
}
fn content(v: &Value) -> Option<String> {
    for k in ["text", "delta", "content"] {
        if let Some(s) = v[k].as_str() {
            return Some(s.into());
        }
    }
    for p in ["/content/text", "/content/content", "/content/content/text"] {
        if let Some(s) = v.pointer(p).and_then(Value::as_str) {
            return Some(s.into());
        }
    }
    None
}
fn blocks(v: &Value) -> Option<String> {
    if let Some(s) = v.as_str() {
        return Some(s.into());
    }
    if let Some(a) = v.as_array() {
        let s = a
            .iter()
            .filter_map(|v| v["text"].as_str().or(v["content"].as_str()))
            .collect::<String>();
        return (!s.is_empty()).then_some(s);
    }
    v["text"]
        .as_str()
        .or(v["content"].as_str())
        .map(String::from)
}
fn split_notice(text: &str) -> (Option<String>, String) {
    let candidate = text.trim_start();
    if !regex::Regex::new(r"^Warning:\s*Skill descriptions were shortened to fit the (?:\d+%\s+)?skills context budget\.").unwrap().is_match(candidate){return(None,text.into())}
    if let Some(separator) = regex::Regex::new(r"\r?\n[\t ]*\r?\n")
        .unwrap()
        .find(candidate)
    {
        (
            Some(candidate[..separator.start()].trim().into()),
            candidate[separator.end()..].trim_start().into(),
        )
    } else {
        (Some(candidate.trim().into()), String::new())
    }
}
fn normalized_tool(v: &Value) -> Value {
    let mut out = json!({"toolCallId":string(first(v,&["toolCallId","tool_call_id","id"]).or(Some(&json!(""))))});
    let m = &v["_meta"];
    if m.as_object().is_some_and(|m| !m.is_empty()) {
        out["meta"] = m.clone();
    }
    putstr(
        &mut out,
        "title",
        first(v, &["title", "name", "toolName", "tool_name"]).and_then(Value::as_str),
    );
    for key in ["kind", "status"] {
        putstr(&mut out, key, v[key].as_str());
    }
    present(
        &mut out,
        "rawInput",
        first(v, &["rawInput", "raw_input", "input", "args"]),
    );
    present(
        &mut out,
        "rawOutput",
        first(v, &["rawOutput", "raw_output", "output", "result"]),
    );
    if out.get("rawOutput").is_none() {
        if let Some(s) = nonempty(&m["terminal_output"]["data"])
            .or(nonempty(&m["terminal_output_delta"]["data"]))
        {
            out["outputDelta"] = json!({"data":s,"separator":""})
        } else if let Some(s) = nonempty(&m["mcp_output_delta"]["data"]) {
            out["outputDelta"] = json!({"data":s,"separator":"\n"})
        }
    }
    if out.get("status").is_none() {
        let exit = &m["terminal_exit"];
        if let Some(code) = first(exit, &["exit_code", "exitCode"]).and_then(Value::as_f64) {
            out["status"] = json!(if code == 0. { "completed" } else { "failed" })
        } else if nonempty(&exit["signal"]).is_some() {
            out["status"] = json!("failed")
        }
    }
    for key in ["content", "locations"] {
        present(&mut out, key, v.get(key).filter(|v| v.is_array()));
    }
    putstr(
        &mut out,
        "toolName",
        coalesce(
            m["claudeCode"].get("toolName"),
            first(v, &["toolName", "tool_name", "name"]),
        )
        .and_then(Value::as_str),
    );
    putstr(&mut out, "parentToolUseId", parent(v));
    out
}
fn parsed_event(session: &str, input: &Value, c: &Value) -> Result<Option<Value>> {
    if input["schema"] == "oma.event.v1" || input["schema_version"] == "oma.event.v1" {
        if let Some(result) = parsed_canonical(session, input, c)? {
            return Ok(Some(result));
        }
    }
    let u = input
        .get("update")
        .filter(|u| u.is_object() || u.is_array())
        .unwrap_or(input);
    let known = [
        "user_message_chunk",
        "agent_message_chunk",
        "agent_thought_chunk",
        "tool_call",
        "tool_call_update",
        "plan",
        "plan_update",
        "plan_removed",
        "available_commands_update",
        "current_mode_update",
        "config_option_update",
        "session_info_update",
        "usage_update",
    ];
    let update = u["sessionUpdate"]
        .as_str()
        .or(input["sessionUpdate"].as_str())
        .or_else(|| u["type"].as_str().filter(|s| known.contains(s)));
    let wire = update.or(u["type"].as_str()).unwrap_or("");
    let mut b = base(&json!(session), c, true);
    let raw_text = u["content"]["text"]
        .as_str()
        .or(u["content"].as_str())
        .or(u["text"].as_str());
    if matches!(wire, "agent_message_chunk" | "agent.message_chunk") {
        if let Some(text) = raw_text.filter(|s| !s.is_empty()) {
            let (notice, transcript) = split_notice(text);
            if notice.is_some() && !transcript.is_empty() {
                let mut data = json!({"text":transcript});
                putstr(
                    &mut data,
                    "message_id",
                    u["messageId"].as_str().or(u["message_id"].as_str()),
                );
                putstr(&mut data, "phase", phase(u, false));
                meta(&mut data, u, true);
                return exact(b, "agent.message_chunk", data).map(Some);
            }
        }
    }
    let mut kind = "";
    let mut text = None;
    let mut basic = true;
    let mut tool = None;
    if let Some(update) = update {
        match update {
            "agent_message_chunk" | "agent_thought_chunk" => {
                text = content(u).filter(|s| !s.is_empty());
                kind = if update == "agent_thought_chunk" {
                    "thought"
                } else {
                    "text"
                };
                if text.is_some()
                    && update == "agent_message_chunk"
                    && phase(u, false) != Some("final_answer")
                {
                    if let Some(raw) = u["content"]["text"].as_str() {
                        let (notice, _) = split_notice(raw.trim());
                        if let Some(notice) = notice {
                            kind = "notice";
                            text = Some(notice)
                        } else if matches!(
                            u["_meta"]["piAcp"]["notify"]["level"].as_str(),
                            Some("warning" | "error")
                        ) {
                            kind = "notice";
                            text = Some(raw.trim().into())
                        }
                    }
                }
                if kind == "text"
                    && text.as_ref().is_some_and(|s| {
                        s.trim()
                            .to_lowercase()
                            .starts_with("falling back from websockets to https transport.")
                    })
                {
                    text = None;
                }
            }
            "tool_call" | "tool_call_update" => {
                if text_field(u, &["toolCallId", "tool_call_id", "id"]).is_some() {
                    tool = Some(normalized_tool(u));
                }
            }
            "available_commands_update" => {
                if let Some(commands) = u
                    .get("availableCommands")
                    .filter(|a| a.is_array())
                    .or_else(|| u.get("available_commands").filter(|a| a.is_array()))
                {
                    let mut data = json!({"commands":commands});
                    meta(&mut data, u, true);
                    return exact(b, "command_catalog.updated", data).map(Some);
                }
            }
            "plan" => {
                let entries = u
                    .get("entries")
                    .filter(|a| a.is_array())
                    .unwrap_or(&u["plan"]["entries"]);
                let mut data = json!({"representation":"items","update_mode":"replace","entries":plan_entries(entries,true)});
                meta(&mut data, u, true);
                return exact(b, "plan.updated", data).map(Some);
            }
            "plan_removed" => {
                let mut data = object();
                putstr(
                    &mut data,
                    "plan_id",
                    text_field(u, &["planId", "plan_id", "id"]),
                );
                meta(&mut data, u, true);
                return exact(b, "plan.removed", data).map(Some);
            }
            "plan_update" => {
                let p = u
                    .get("plan")
                    .filter(|p| p.is_object() || p.is_array())
                    .unwrap_or(u);
                let plan_id = text_field(p, &["planId", "plan_id", "id"]);
                let content = p
                    .get("content")
                    .filter(|p| p.is_object() || p.is_array())
                    .unwrap_or(p);
                let mut data = json!({"representation":"items","update_mode":"replace"});
                putstr(&mut data, "plan_id", plan_id);
                if content["entries"].is_array() {
                    data["entries"] = json!(plan_entries(&content["entries"], true));
                } else if let Some(markdown) = content["markdown"]
                    .as_str()
                    .or(content["content"].as_str())
                    .filter(|s| !s.is_empty())
                {
                    data["representation"] = json!("markdown");
                    let mut document = json!({"markdown":markdown});
                    putstr(&mut document, "id", plan_id);
                    putstr(
                        &mut document,
                        "title",
                        p["title"].as_str().filter(|s| !s.is_empty()),
                    );
                    data["document"] = document;
                } else if let Some(uri) = nonempty(&p["uri"]).or(nonempty(&content["uri"])) {
                    data["representation"] = json!("file");
                    let mut document = json!({"uri":uri});
                    putstr(&mut document, "id", plan_id);
                    putstr(
                        &mut document,
                        "title",
                        p["title"].as_str().filter(|s| !s.is_empty()),
                    );
                    data["document"] = document;
                } else {
                    return exact(
                        b,
                        "system.message",
                        json!({"text":format!("Plan updated: {}",u)}),
                    )
                    .map(Some);
                }
                meta(&mut data, u, true);
                return exact(b, "plan.updated", data).map(Some);
            }
            _ => {}
        }
    } else {
        match wire {
            "agent.message_chunk" => {
                text = u["delta"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                kind = "text"
            }
            "agent.message" => {
                text = blocks(&u["content"]).filter(|s| !s.is_empty());
                kind = "text"
            }
            "agent.thinking_chunk" => {
                text = u["delta"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                kind = "thought"
            }
            "agent.thinking" => {
                text = u["text"]
                    .as_str()
                    .map(String::from)
                    .or_else(|| blocks(&u["content"]))
                    .filter(|s| !s.is_empty());
                kind = "thought"
            }
            "text" | "thought" => {
                text = u["text"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                kind = wire
            }
            "promptError" => {
                text = u["error"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                kind = "text";
                basic = false
            }
            "promptComplete" => {
                return exact(b, "system.message", json!({"text":"Turn complete"})).map(Some);
            }
            "session.error" => {
                if let Some(text) = nonempty(&u["error"]) {
                    return exact(b, "system.message", json!({"text":text})).map(Some);
                }
            }
            "agent.tool_use" => {
                if u["id"].is_string() {
                    let mut t = json!({"toolCallId":u["id"],"title":u["name"].as_str().unwrap_or("tool"),"rawInput":u.get("input").filter(|v|!v.is_null()).cloned().unwrap_or(json!({})),"status":"pending"});
                    putstr(&mut t, "toolName", u["name"].as_str());
                    tool = Some(t)
                }
            }
            "agent.tool_result" => {
                if u["tool_use_id"].is_string() {
                    let mut t = json!({"toolCallId":u["tool_use_id"],"status":if truthy(&u["is_error"]){"failed"}else{"completed"}});
                    if let Some(s) = blocks(&u["content"]) {
                        t["rawOutput"] = json!(s)
                    } else {
                        copy(&mut t, "rawOutput", u, "content");
                    }
                    tool = Some(t)
                }
            }
            _ => {}
        }
    }
    if let Some(tool) = tool {
        let status = tool["status"].as_str().unwrap_or("").to_lowercase();
        let ty = match status.as_str() {
            "completed" | "complete" => "tool.completed",
            "failed" | "error" => "tool.failed",
            "cancelled" | "canceled" => "tool.cancelled",
            _ => {
                if wire == "tool_call_update" {
                    "tool.progress"
                } else {
                    "tool.started"
                }
            }
        };
        b["work_item_id"] = tool["toolCallId"].clone();
        optional_truthy(&mut b, "parent_id", &tool, "parentToolUseId");
        let mut data = json!({"tool_call_id":tool["toolCallId"]});
        for (dest, src) in [
            ("title", "title"),
            ("kind", "kind"),
            ("status", "status"),
            ("tool_name", "toolName"),
            ("content", "content"),
            ("locations", "locations"),
            ("adapter_meta", "meta"),
        ] {
            optional_truthy(&mut data, dest, &tool, src);
        }
        copy(&mut data, "raw_input", &tool, "rawInput");
        copy(&mut data, "raw_output", &tool, "rawOutput");
        if let Some(delta) = tool.get("outputDelta") {
            data["output"] = json!({"kind":"text","data":delta["data"],"append":true,"separator":delta["separator"]});
        }
        return exact(b, ty, data).map(Some);
    }
    if let Some(mut text) = text {
        if kind == "thought" {
            text = regex::Regex::new(r"(?s)<!--.*?-->")
                .unwrap()
                .replace_all(&text, "")
                .into_owned();
            if text.is_empty() {
                return Ok(None);
            }
        }
        if kind == "notice" {
            let mut data = json!({"text":text,"tone":"warning"});
            meta(&mut data, u, true);
            return exact(b, "system.notice", data).map(Some);
        }
        let (notice, transcript) = if kind == "text" {
            split_notice(&text)
        } else {
            (None, text.clone())
        };
        if kind == "text" && notice.is_some() && transcript.is_empty() {
            let mut data = json!({"text":notice.unwrap(),"tone":"warning"});
            meta(&mut data, u, true);
            return exact(b, "system.notice", data).map(Some);
        }
        if transcript.is_empty() {
            return Ok(None);
        }
        let mut data = json!({"text":transcript});
        if basic {
            putstr(&mut b, "parent_id", parent(u));
            putstr(
                &mut data,
                "message_id",
                text_field(u, &["messageId", "message_id"]),
            );
            if kind == "text" {
                putstr(&mut data, "phase", phase(u, true));
            }
        }
        copy(&mut data, "content", u, "content");
        meta(&mut data, u, true);
        return exact(
            b,
            if kind == "thought" {
                "agent.thinking"
            } else if matches!(wire, "agent_message" | "agent.message") {
                "agent.message"
            } else {
                "agent.message_chunk"
            },
            data,
        )
        .map(Some);
    }
    Ok(None)
}
pub fn decode_acp_session_update(session: &str, input: &Value, c: &Value) -> Result<Value> {
    let b = base(&json!(session), c, true);
    if input["schema_version"] == "oma.event.v1"
        && input["event_id"].is_string()
        && input["type"].is_string()
        && input["session_id"].is_string()
        && input["source"]["kind"].is_string()
        && input["occurred_at"].is_string()
        && input.get("data").is_some()
    {
        if input["session_id"] == session {
            return Ok(managed_result(input.clone(), "exact", json!([])));
        }
        return raw(
            b,
            input,
            c,
            "session/update",
            None,
            "malformed",
            "openma_session_mismatch",
            "Canonical event belongs to a different session",
        );
    }
    let outer = input
        .get("update")
        .filter(|v| v.is_object())
        .unwrap_or(input);
    if !outer.is_object() {
        return raw(
            b,
            input,
            c,
            "session/update",
            None,
            "malformed",
            "acp_session_update_malformed",
            "Malformed ACP session update",
        );
    }
    if let Some(parsed) = parsed_event(session, input, c)? {
        return Ok(parsed);
    }
    let Some(ty) = outer["sessionUpdate"].as_str().or(outer["type"].as_str()) else {
        return raw(
            b,
            input,
            c,
            "session/update",
            None,
            "malformed",
            "acp_session_update_malformed",
            "ACP session update has no discriminant",
        );
    };
    let mut update = outer.clone();
    update["sessionUpdate"] = json!(ty);
    decode_acp_session_notification(&json!({"sessionId":session,"update":update}), c)
}
fn parsed_canonical(session: &str, input: &Value, c: &Value) -> Result<Option<Value>> {
    let ty = input["type"].as_str().unwrap_or("");
    let data = &input["data"];
    let mut b = base(&json!(session), c, true);
    if matches!(
        ty,
        "agent.message" | "agent.message_chunk" | "agent.thinking"
    ) {
        let Some(mut text) = nonempty(&data["text"])
            .map(String::from)
            .or_else(|| blocks(&data["content"]))
            .filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };
        let thinking = ty == "agent.thinking";
        if thinking {
            text = regex::Regex::new(r"(?s)<!--.*?-->")
                .unwrap()
                .replace_all(&text, "")
                .into_owned();
        }
        let (notice, text) = if thinking {
            (None, text)
        } else {
            split_notice(&text)
        };
        let mut out = json!({"text":text});
        if notice.is_some() && text.is_empty() {
            out["text"] = json!(notice.unwrap());
            out["tone"] = json!("warning");
            meta(&mut out, input, true);
            return exact(b, "system.notice", out).map(Some);
        }
        optional_truthy(&mut b, "parent_id", input, "parent_id");
        putstr(
            &mut out,
            "message_id",
            text_field(data, &["message_id", "messageId"]),
        );
        if !thinking && matches!(data["phase"].as_str(), Some("commentary" | "final_answer")) {
            out["phase"] = data["phase"].clone();
        }
        copy(&mut out, "content", input, "content");
        meta(&mut out, input, true);
        return exact(b, ty, out).map(Some);
    }
    if matches!(
        ty,
        "tool.started" | "tool.progress" | "tool.completed" | "tool.failed" | "tool.cancelled"
    ) {
        let Some(id) = text_field(data, &["tool_call_id", "toolCallId", "id"]) else {
            return Ok(None);
        };
        let mut raw = json!({"toolCallId":id});
        for (dest, src) in [
            ("title", "title"),
            ("kind", "kind"),
            ("status", "status"),
            ("rawInput", "raw_input"),
            ("rawInput", "rawInput"),
            ("rawOutput", "raw_output"),
            ("rawOutput", "rawOutput"),
            ("content", "content"),
            ("locations", "locations"),
            ("toolName", "tool_name"),
            ("_meta", "adapter_meta"),
        ] {
            copy(&mut raw, dest, data, src);
        }
        if data.get("raw_output").is_none()
            && data.get("rawOutput").is_none()
            && data["error"].is_string()
        {
            raw["rawOutput"] = data["error"].clone();
        }
        copy(&mut raw, "parentToolUseId", input, "parent_id");
        let mut tool = normalized_tool(&raw);
        if matches!(ty, "tool.completed" | "tool.failed" | "tool.cancelled") {
            tool["status"] = json!(ty.strip_prefix("tool.").unwrap());
        }
        if tool.get("rawOutput").is_none() {
            if let Some(text) = nonempty(&data["output"]["data"]) {
                tool["outputDelta"] = json!({"data":text,"separator":data["output"]["separator"].as_str().unwrap_or(if data["output"]["kind"]=="mcp"{"\n"}else{""})});
            }
        }
        b["work_item_id"] = json!(id);
        optional_truthy(&mut b, "parent_id", &tool, "parentToolUseId");
        let status = tool["status"].as_str().unwrap_or("").to_lowercase();
        let ty = match status.as_str() {
            "completed" | "complete" => "tool.completed",
            "failed" | "error" => "tool.failed",
            "cancelled" | "canceled" => "tool.cancelled",
            _ => "tool.started",
        };
        let mut out = json!({"tool_call_id":id});
        for (dest, src) in [
            ("title", "title"),
            ("kind", "kind"),
            ("status", "status"),
            ("tool_name", "toolName"),
            ("content", "content"),
            ("locations", "locations"),
            ("adapter_meta", "meta"),
        ] {
            optional_truthy(&mut out, dest, &tool, src);
        }
        copy(&mut out, "raw_input", &tool, "rawInput");
        copy(&mut out, "raw_output", &tool, "rawOutput");
        if let Some(delta) = tool.get("outputDelta") {
            out["output"] = json!({"kind":"text","data":delta["data"],"append":true,"separator":delta["separator"]});
        }
        return exact(b, ty, out).map(Some);
    }
    if ty == "plan.updated" {
        let doc = &data["document"];
        let markdown = nonempty(&doc["markdown"]).or(nonempty(&data["markdown"]));
        let uri = nonempty(&doc["uri"]).or(nonempty(&data["uri"]));
        let mut document = object();
        putstr(&mut document, "id", nonempty(&doc["id"]));
        putstr(&mut document, "title", nonempty(&doc["title"]));
        if let Some(text) = markdown {
            document["markdown"] = json!(text);
        } else if let Some(uri) = uri {
            document["uri"] = json!(uri);
        }
        if data["entries"].is_array() {
            let mut out = json!({"representation":if markdown.is_some(){"markdown"}else if uri.is_some(){"file"}else{"items"},"update_mode":if data["update_mode"]=="merge"{"merge"}else{"replace"},"entries":plan_entries(&data["entries"],true)});
            putstr(
                &mut out,
                "plan_id",
                text_field(data, &["plan_id", "planId", "id"]),
            );
            if markdown.is_some() || uri.is_some() {
                out["document"] = document;
            }
            meta(&mut out, input, true);
            return exact(b, "plan.updated", out).map(Some);
        } else if markdown.is_some() || uri.is_some() {
            let mut out = json!({"representation":if markdown.is_some(){"markdown"}else{"file"},"update_mode":"replace","document":document});
            putstr(&mut out, "plan_id", nonempty(&doc["id"]));
            meta(&mut out, input, true);
            return exact(b, "plan.updated", out).map(Some);
        }
    }
    if matches!(ty, "plan.completed" | "plan.removed") {
        let mut out = object();
        putstr(
            &mut out,
            "plan_id",
            text_field(data, &["plan_id", "planId", "id"]),
        );
        meta(&mut out, input, true);
        return exact(b, "plan.removed", out).map(Some);
    }
    Ok(None)
}
