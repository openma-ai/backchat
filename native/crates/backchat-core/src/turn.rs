//! Incremental turn projection, ported from common 0.11.1 and Backchat reduce-turn.ts.
//! Snapshot shape is deliberately identical to the original TypeScript reducer.
use serde_json::{Value, json};
use std::collections::HashMap;
fn s(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}
fn field<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| s(&v[*k]))
}
fn first<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().filter_map(|k| v.get(*k)).find(|v| !v.is_null())
}
fn put(out: &mut Value, key: &str, value: Option<&Value>) {
    if let Some(v) = value {
        out[key] = v.clone();
    }
}
fn putstr(out: &mut Value, key: &str, value: Option<&str>) {
    if let Some(v) = value {
        out[key] = json!(v);
    }
}
fn inner(v: &Value) -> &Value {
    v.get("update").filter(|u| u.is_object()).unwrap_or(v)
}
fn canonical(v: &Value) -> bool {
    v["schema"] == "oma.event.v1" || v["schema_version"] == "oma.event.v1"
}
fn text(v: &Value) -> Option<String> {
    for key in ["text", "delta", "content"] {
        if let Some(s) = v[key].as_str() {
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
        let t = a
            .iter()
            .filter_map(|v| v["text"].as_str().or_else(|| v["content"].as_str()))
            .collect::<String>();
        return (!t.is_empty()).then_some(t);
    }
    v["text"]
        .as_str()
        .or_else(|| v["content"].as_str())
        .map(String::from)
}
fn thought(t: &str) -> String {
    regex::Regex::new(r"(?s)<!--.*?-->")
        .unwrap()
        .replace_all(t, "")
        .into_owned()
}
fn plan_entries(v: &Value, strict: bool) -> Vec<Value> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|e| e.is_object())
        .filter(|e| !strict || e["content"].as_str().is_some_and(|s| !s.trim().is_empty()))
        .map(|e| {
            let mut out = json!({"content":e["content"].as_str().unwrap_or("")});
            putstr(&mut out, "id", s(&e["id"]));
            if matches!(e["priority"].as_str(), Some("high" | "medium" | "low")) {
                out["priority"] = e["priority"].clone()
            }
            if matches!(
                e["status"].as_str(),
                Some("pending" | "in_progress" | "completed" | "cancelled")
            ) {
                out["status"] = e["status"].clone()
            } else if !strict {
                out["status"] = json!("pending")
            }
            out
        })
        .collect()
}
fn merge_plan(current: &mut Vec<Value>, updates: Vec<Value>) {
    for u in updates {
        let index = s(&u["id"]).and_then(|id| current.iter().position(|e| e["id"] == id));
        if let Some(i) = index {
            current[i]
                .as_object_mut()
                .unwrap()
                .extend(u.as_object().unwrap().clone())
        } else {
            current.push(u)
        }
    }
}
fn normalize_tool(v: &Value) -> Value {
    let id = first(v, &["toolCallId", "tool_call_id", "id"])
        .cloned()
        .unwrap_or(json!(""));
    let id = id
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| id.to_string());
    let mut out = json!({"toolCallId":id});
    let meta = &v["_meta"];
    if meta.as_object().is_some_and(|m| !m.is_empty()) {
        out["meta"] = meta.clone()
    }
    putstr(
        &mut out,
        "title",
        first(v, &["title", "name", "toolName", "tool_name"]).and_then(Value::as_str),
    );
    for k in ["kind", "status"] {
        putstr(&mut out, k, v[k].as_str())
    }
    put(
        &mut out,
        "rawInput",
        first(v, &["rawInput", "raw_input", "input", "args"]),
    );
    put(
        &mut out,
        "rawOutput",
        first(v, &["rawOutput", "raw_output", "output", "result"]),
    );
    if out.get("rawOutput").is_none() {
        if let Some(t) = s(&meta["terminal_output"]["data"])
            .or_else(|| s(&meta["terminal_output_delta"]["data"]))
        {
            out["outputDelta"] = json!({"data":t,"separator":""})
        } else if let Some(t) = s(&meta["mcp_output_delta"]["data"]) {
            out["outputDelta"] = json!({"data":t,"separator":"\n"})
        }
    }
    if out.get("status").is_none() {
        let exit = &meta["terminal_exit"];
        if let Some(code) = first(exit, &["exit_code", "exitCode"]).and_then(Value::as_f64) {
            out["status"] = json!(if code == 0. { "completed" } else { "failed" })
        } else if s(&exit["signal"]).is_some() {
            out["status"] = json!("failed")
        }
    }
    for k in ["content", "locations"] {
        put(&mut out, k, v.get(k).filter(|v| v.is_array()))
    }
    putstr(
        &mut out,
        "toolName",
        meta["claudeCode"]["toolName"]
            .as_str()
            .or_else(|| first(v, &["toolName", "tool_name", "name"]).and_then(Value::as_str)),
    );
    putstr(
        &mut out,
        "parentToolUseId",
        s(&meta["claudeCode"]["parentToolUseId"])
            .or_else(|| field(v, &["parentToolUseId", "parent_tool_use_id"])),
    );
    out
}
fn project_canonical(event: &Value) -> Value {
    if !canonical(event) {
        return event.clone();
    }
    let data = &event["data"];
    let ty = event["type"].as_str().unwrap_or("");
    if matches!(
        ty,
        "agent.message" | "agent.message_chunk" | "agent.thinking"
    ) {
        if let Some(t) = data["text"]
            .as_str()
            .or_else(|| data["content"].as_str())
            .or_else(|| data["content"]["text"].as_str())
            .filter(|s| !s.is_empty())
        {
            let mut v = json!({"type":if ty=="agent.thinking"{"thought"}else{"text"},"text":t});
            putstr(&mut v, "messageId", data["message_id"].as_str());
            if ty != "agent.thinking" && data["phase"].is_string() {
                v["_meta"] = json!({"codex":{"phase":data["phase"]}})
            } else if data["adapter_meta"].is_object() {
                v["_meta"] = data["adapter_meta"].clone()
            }
            return v;
        }
    }
    if matches!(
        ty,
        "tool.started" | "tool.progress" | "tool.completed" | "tool.failed" | "tool.cancelled"
    ) {
        let id = first(data, &["tool_call_id", "toolCallId"]).or_else(|| event.get("parent_id"));
        if let Some(id) = id.and_then(s) {
            let denied = data["outcome"] == "denied" || data["reason"] == "denied";
            let status = if denied {
                "denied"
            } else {
                data["status"].as_str().unwrap_or(match ty {
                    "tool.started" => "pending",
                    "tool.progress" => "in_progress",
                    "tool.completed" => "completed",
                    "tool.cancelled" => "cancelled",
                    _ => "failed",
                })
            };
            let mut v = json!({"sessionUpdate":if ty=="tool.started"{"tool_call"}else{"tool_call_update"},"toolCallId":id,"status":status});
            for k in ["title", "kind"] {
                putstr(&mut v, k, data[k].as_str())
            }
            putstr(&mut v, "toolName", data["tool_name"].as_str());
            put(&mut v, "rawInput", data.get("raw_input"));
            let output = first(data, &["raw_output", "rawOutput"])
                .or_else(|| data["output"].get("data").filter(|v| v.is_string()))
                .or_else(|| data.get("error").filter(|v| !v.is_null()))
                .or_else(|| if denied { None } else { data.get("reason") });
            put(&mut v, "rawOutput", output);
            for k in ["content", "locations"] {
                put(&mut v, k, data.get(k).filter(|v| v.is_array()))
            }
            let mut meta = data
                .get("adapter_meta")
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or(json!({}));
            if denied {
                meta["permissionOutcome"] = json!("denied")
            }
            if !meta.as_object().unwrap().is_empty() {
                v["_meta"] = meta
            }
            return v;
        }
    }
    if matches!(ty, "plan.updated" | "plan.completed") {
        if data["representation"] == "markdown" && data["document"].is_object() {
            let d = &data["document"];
            let mut p = json!({"content":{"markdown":d["markdown"]}});
            put(
                &mut p,
                "id",
                first(d, &["id"]).or_else(|| data.get("plan_id")),
            );
            put(&mut p, "title", d.get("title"));
            return json!({"sessionUpdate":"plan_update","plan":p});
        }
        return json!({"sessionUpdate":"plan","entries":data.get("entries").filter(|v|v.is_array()).cloned().unwrap_or(json!([]))});
    }
    if ty == "plan.removed" {
        let mut p = json!({"sessionUpdate":"plan_removed"});
        put(&mut p, "planId", data.get("plan_id"));
        return p;
    }
    event.clone()
}
/// Shared thought clock uses the same ACP parsing as transcript projection.
pub fn thought_message_id(event: &Value) -> Option<String> {
    let parsed=parse(&project_canonical(event));
    (parsed["kind"]=="thought").then(||parsed["messageId"].as_str().unwrap_or("").to_owned())
}
fn parse(event: &Value) -> Value {
    let v = inner(event);
    let ty = v["type"].as_str().unwrap_or("");
    let update = v["sessionUpdate"]
        .as_str()
        .or_else(|| event["sessionUpdate"].as_str())
        .unwrap_or(ty);
    let mut out = json!({"kind":"silent"});
    if canonical(event)
        && event["type"] == "user.message"
        && event["data"]["input_kind"] == "steering"
        && event["data"]["outcome"] == "injected"
    {
        let d = &event["data"];
        out = json!({"kind":"user_input","text":s(&d["text"]).map(String::from).or_else(||blocks(&d["content"])).unwrap_or_default()});
        // The checkpoint accidentally stored the parent turn ID here. Read
        // its explicit client_id first while preserving original canonical IDs.
        putstr(&mut out, "clientId", s(&d["client_id"]).or_else(||s(&event["turn_id"])));
        putstr(&mut out, "startedAt", s(&event["occurred_at"]));
        for k in ["attachments", "annotations"] {
            put(&mut out, k, d.get(k).filter(|v| v.is_array()))
        }
        return out;
    }
    if matches!(
        update,
        "agent_message_chunk"
            | "agent_thought_chunk"
            | "text"
            | "thought"
            | "agent.message_chunk"
            | "agent.message"
            | "agent.thinking_chunk"
            | "agent.thinking"
            | "promptError"
    ) {
        let is_thought = matches!(
            update,
            "agent_thought_chunk" | "thought" | "agent.thinking_chunk" | "agent.thinking"
        );
        let raw = if update == "promptError" {
            v["error"].as_str().map(String::from)
        } else if matches!(update, "agent.message" | "agent.thinking") {
            v["text"]
                .as_str()
                .map(String::from)
                .or_else(|| blocks(&v["content"]))
        } else {
            text(v)
        };
        if let Some(t) = raw.filter(|s| !s.is_empty()) {
            if update == "agent_message_chunk" {
                if t.trim()
                    .to_lowercase()
                    .starts_with("falling back from websockets to https transport.")
                {
                    return out;
                }
                if v["_meta"]["codex"]["phase"] != "final_answer" {
                    let level = v["_meta"]["piAcp"]["notify"]["level"]
                        .as_str()
                        .unwrap_or("");
                    let content = v["content"]["text"].as_str().unwrap_or("").trim();
                    if matches!(level,"warning"|"error")||regex::Regex::new(r"^Warning:\s*Skill descriptions were shortened to fit the (?:\d+%\s+)?skills context budget\.").unwrap().is_match(content){return out}
                }
            }
            let t = if is_thought { thought(&t) } else { t };
            if t.is_empty() {
                return out;
            }
            out = json!({"kind":if is_thought{"thought"}else{"text"},"text":t});
            putstr(
                &mut out,
                "messageId",
                field(v, &["messageId", "message_id"]),
            );
            let phase = if matches!(v["phase"].as_str(), Some("commentary" | "final_answer")) {
                s(&v["phase"])
            } else {
                s(&v["_meta"]["codex"]["phase"])
                    .filter(|p| matches!(*p, "commentary" | "final_answer"))
            };
            if !is_thought {
                putstr(&mut out, "phase", phase)
            }
            return out;
        }
        return out;
    }
    if matches!(update, "tool_call" | "tool_call_update") {
        if field(v, &["toolCallId", "tool_call_id", "id"]).is_some() {
            return json!({"kind":"tool_call","tool":normalize_tool(v)});
        }
        return out;
    }
    if update == "agent.tool_use" && v["id"].is_string() {
        let mut tool = json!({"toolCallId":v["id"],"title":v["name"].as_str().unwrap_or("tool"),"rawInput":v.get("input").cloned().unwrap_or(json!({})),"status":"pending"});
        putstr(&mut tool, "toolName", v["name"].as_str());
        return json!({"kind":"tool_call","tool":tool});
    }
    if update == "agent.tool_result" && v["tool_use_id"].is_string() {
        return json!({"kind":"tool_call","tool":{"toolCallId":v["tool_use_id"],"rawOutput":blocks(&v["content"]).map(Value::String).unwrap_or(v["content"].clone()),"status":if v["is_error"]==true{"failed"}else{"completed"}}});
    }
    if update == "plan" {
        return json!({"kind":"plan","plan":plan_entries(v.get("entries").filter(|v|v.is_array()).unwrap_or(&v["plan"]["entries"]),false)});
    }
    if update == "plan_update" {
        let p = v.get("plan").filter(|v| v.is_object()).unwrap_or(v);
        let content = p.get("content").filter(|v| v.is_object()).unwrap_or(p);
        let id = field(p, &["planId", "plan_id", "id"]);
        if content["entries"].is_array() {
            out = json!({"kind":"plan","plan":plan_entries(&content["entries"],false)});
            putstr(&mut out, "planId", id);
            return out;
        }
        let markdown = content["markdown"]
            .as_str()
            .or_else(|| content["content"].as_str())
            .filter(|s| !s.is_empty());
        let uri = s(&p["uri"]).or_else(|| s(&content["uri"]));
        if markdown.is_some() || uri.is_some() {
            let mut d = json!({});
            putstr(&mut d, "id", id);
            putstr(&mut d, "title", p["title"].as_str());
            if let Some(m) = markdown {
                d["markdown"] = json!(m)
            } else {
                d["type"] = json!("file");
                d["uri"] = json!(uri.unwrap())
            }
            return json!({"kind":"plan_document","document":d});
        }
        return json!({"kind":"note","note":format!("Plan updated: {}",v)});
    }
    if update == "plan_removed" {
        out = json!({"kind":"plan_removed"});
        putstr(&mut out, "planId", field(v, &["planId", "plan_id", "id"]));
        return out;
    }
    if update == "promptComplete" {
        return json!({"kind":"note","note":"Turn complete"});
    }
    if update == "session.error" && s(&v["error"]).is_some() {
        return json!({"kind":"note","note":v["error"]});
    }
    out
}
#[derive(Default)]
pub struct TurnProjector {
    raw_protocol_events: Vec<Value>,
    timeline: Vec<Value>,
    tools: Vec<Value>,
    tool_indices: HashMap<String, usize>,
    compactions: HashMap<String, usize>,
    open: Option<(String, Value, Value)>,
    thought: String,
    assistant: String,
    plan: Vec<Value>,
    plan_id: Option<String>,
    plan_document: Option<Value>,
    notes: Vec<Value>,
    canonical_plan: Option<Vec<Value>>,
    canonical_plan_id: Option<String>,
    canonical_document: Option<Value>,
    has_plan_lifecycle: bool,
    outputs: HashMap<String, String>,
}
impl TurnProjector {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn raw_protocol_events(&self)->&[Value]{&self.raw_protocol_events}
    pub fn apply(&mut self, event: Value) {
        if let Some(raw)=crate::protocol_inspector::inspect_raw_payload(&event){self.raw_protocol_events.push(raw);}
        self.apply_plan_lifecycle(&event);
        let mut payload = project_canonical(&event);
        if canonical(&event)
            && event["type"]
                .as_str()
                .is_some_and(|t| t.starts_with("tool."))
        {
            let d = &event["data"];
            if let (Some(id), Some(output)) = (
                first(d, &["tool_call_id", "toolCallId"])
                    .or_else(|| event.get("parent_id"))
                    .and_then(s),
                d["output"]["data"].as_str(),
            ) {
                let next = if d["output"]["append"] == true {
                    format!(
                        "{}{output}",
                        self.outputs.get(id).map(String::as_str).unwrap_or("")
                    )
                } else {
                    output.into()
                };
                self.outputs.insert(id.into(), next.clone());
                payload["rawOutput"] = json!(next);
            }
        }
        let raw = if payload["type"] == "raw.event" {
            &payload["data"]["payload"]
        } else {
            &payload
        };
        let wire = inner(raw);
        if matches!(
            wire["sessionUpdate"].as_str(),
            Some("compaction_update" | "compaction_summary_chunk")
        ) {
            self.compaction(wire);
            return;
        }
        let parsed = parse(&payload);
        let kind = parsed["kind"].as_str().unwrap_or("");
        match kind {
            "text" | "thought" => {
                let timeline_kind = if kind == "text" {
                    "assistant_text"
                } else {
                    "thought"
                };
                let t = parsed["text"].as_str().unwrap_or("");
                if kind == "text" {
                    self.assistant.push_str(t)
                } else {
                    self.thought.push_str(t)
                }
                let msg = parsed["messageId"].clone();
                let phase = parsed["phase"].clone();
                let same = self.open.as_ref().is_some_and(|(k, m, p)| {
                    k == timeline_kind && *m == msg && (kind == "thought" || *p == phase)
                });
                if same {
                    let last = self.timeline.last_mut().unwrap();
                    last["text"] = json!(format!("{}{t}", last["text"].as_str().unwrap_or("")))
                } else {
                    let mut item =
                        json!({"kind":timeline_kind,"segmentId":self.timeline.len(),"text":t});
                    if kind == "thought" {
                        putstr(&mut item, "messageId", s(&msg))
                    } else {
                        putstr(&mut item, "phase", s(&phase))
                    }
                    self.timeline.push(item)
                }
                self.open = Some((timeline_kind.into(), msg, phase));
            }
            "tool_call" => {
                let incoming = &parsed["tool"];
                let Some(id) = s(&incoming["toolCallId"]) else {
                    return;
                };
                let old_index = self.tool_indices.get(id).copied();
                let mut next = old_index
                    .map(|i| self.tools[i].clone())
                    .unwrap_or(json!({"toolCallId":id}));
                for k in [
                    "title",
                    "kind",
                    "status",
                    "toolName",
                    "parentToolUseId",
                    "content",
                    "locations",
                ] {
                    put(&mut next, k, incoming.get(k))
                }
                if let Some(meta) = incoming.get("meta") {
                    let mut merged = next.get("meta").cloned().unwrap_or(json!({}));
                    merged
                        .as_object_mut()
                        .unwrap()
                        .extend(meta.as_object().unwrap().clone());
                    next["meta"] = merged
                }
                if let Some(input) = incoming.get("rawInput") {
                    let empty = |v: &Value| {
                        v.is_null()
                            || v.as_object().is_some_and(|o| o.is_empty())
                            || v.as_array().is_some_and(|a| a.is_empty())
                    };
                    if !(empty(input) && !empty(&next["rawInput"])) {
                        next["rawInput"] = input.clone()
                    }
                }
                if let Some(output) = incoming.get("rawOutput") {
                    next["rawOutput"] = output.clone()
                } else if let Some(delta) = incoming.get("outputDelta") {
                    let previous = next["rawOutput"].as_str().unwrap_or("");
                    let data = delta["data"].as_str().unwrap_or("");
                    let sep = delta["separator"].as_str().unwrap_or("");
                    next["rawOutput"] = json!(if previous.is_empty() {
                        data.into()
                    } else if sep.is_empty() || previous.ends_with(sep) || data.starts_with(sep) {
                        format!("{previous}{data}")
                    } else {
                        format!("{previous}{sep}{data}")
                    })
                }
                if next["status"] == "in_progress"
                    && next["content"].as_array().is_some_and(|a| {
                        a.iter()
                            .any(|b| b["type"] == "content" && b["content"]["type"] == "image")
                    })
                {
                    next["status"] = json!("completed")
                }
                if let Some(i) = old_index {
                    self.tools[i] = next
                } else {
                    self.tool_indices.insert(id.into(), self.tools.len());
                    self.tools.push(next);
                    self.open = None;
                    self.timeline.push(json!({"kind":"tool","toolCallId":id}))
                }
            }
            "user_input" => {
                self.open = None;
                self.timeline.push(parsed)
            }
            "plan" => {
                self.plan = parsed["plan"].as_array().cloned().unwrap_or_default();
                self.plan_id = s(&parsed["planId"]).map(String::from);
            }
            "plan_document" => {
                self.plan_document = Some(parsed["document"].clone());
                self.plan_id = s(&parsed["document"]["id"]).map(String::from);
            }
            "plan_removed" => {
                if parsed.get("planId").is_none()
                    || parsed["planId"].as_str() == self.plan_id.as_deref()
                {
                    self.plan.clear();
                    self.plan_document = None;
                    self.plan_id = None
                }
            }
            "note" => self.notes.push(parsed["note"].clone()),
            _ => {}
        }
    }
    fn compaction(&mut self, wire: &Value) {
        let Some(id) = s(&wire["compactionId"]) else {
            return;
        };
        let chunk = wire["sessionUpdate"] == "compaction_summary_chunk";
        if (!chunk && !wire["status"].is_string()) || (chunk && !wire["content"].is_object()) {
            return;
        }
        let index = self.compactions.get(id).copied();
        let mut next = index
            .map(|i| self.timeline[i]["compaction"].clone())
            .unwrap_or(json!({"id":id,"status":"in_progress"}));
        if chunk {
            let mut summary = next["summary"].as_array().cloned().unwrap_or_default();
            summary.push(wire["content"].clone());
            next["summary"] = json!(summary)
        } else {
            next["status"] = wire["status"].clone();
            for (from, to) in [
                ("summary", "summary"),
                ("error", "error"),
                ("_meta", "meta"),
            ] {
                if let Some(v) = wire.get(from) {
                    if v.is_null() {
                        next.as_object_mut().unwrap().remove(to);
                    } else if (from == "summary" && v.is_array())
                        || (from == "error" && v.is_string())
                        || (from == "_meta" && v.is_object())
                    {
                        next[to] = v.clone()
                    }
                }
            }
        }
        let item = json!({"kind":"compaction","compaction":next});
        if let Some(i) = index {
            self.timeline[i] = item
        } else {
            self.open = None;
            self.compactions.insert(id.into(), self.timeline.len());
            self.timeline.push(item)
        }
    }
    fn apply_plan_lifecycle(&mut self, e: &Value) {
        let data = if canonical(e) { Some(&e["data"]) } else { None };
        let ty = e["type"].as_str().unwrap_or("");
        if matches!(ty, "plan.updated" | "plan.completed") {
            self.has_plan_lifecycle = true;
            let d = data.unwrap_or(&Value::Null);
            if d["entries"].is_array() {
                if let Some(id) = d["plan_id"].as_str() {
                    self.canonical_plan_id = Some(id.into())
                }
                let entries = plan_entries(&d["entries"], true);
                if d["update_mode"] == "merge" {
                    merge_plan(self.canonical_plan.get_or_insert_with(Vec::new), entries)
                } else {
                    self.canonical_plan = Some(entries)
                }
            }
            if let Some(doc) = d.get("document").filter(|v| v.is_object()) {
                let mut out = json!({});
                putstr(
                    &mut out,
                    "id",
                    doc["id"]
                        .as_str()
                        .or_else(|| d["plan_id"].as_str())
                        .filter(|s| !s.is_empty()),
                );
                for k in ["title", "markdown", "uri"] {
                    putstr(&mut out, k, doc[k].as_str())
                }
                self.canonical_document = Some(out)
            }
        } else if ty == "plan.removed" {
            self.remove_plan(data.and_then(|d| d["plan_id"].as_str()))
        } else if data.is_none() {
            let raw = inner(e);
            let update = raw["sessionUpdate"]
                .as_str()
                .or_else(|| raw["session_update"].as_str())
                .unwrap_or("");
            if matches!(update, "plan" | "plan_update") {
                self.has_plan_lifecycle = true;
                let p = raw.get("plan").filter(|v| v.is_object()).unwrap_or(raw);
                let entries = raw
                    .get("entries")
                    .filter(|v| v.is_array())
                    .or_else(|| p.get("entries").filter(|v| v.is_array()))
                    .or_else(|| p["content"].get("entries").filter(|v| v.is_array()));
                if let Some(entries) = entries {
                    if let Some(id) = field(p, &["planId", "plan_id", "id"]) {
                        self.canonical_plan_id = Some(id.into())
                    }
                    let mode = first(p, &["updateMode", "update_mode"])
                        .or_else(|| first(raw, &["updateMode", "update_mode"]));
                    let entries = plan_entries(entries, true);
                    if mode == Some(&json!("merge")) {
                        merge_plan(self.canonical_plan.get_or_insert_with(Vec::new), entries)
                    } else {
                        self.canonical_plan = Some(entries)
                    }
                }
            } else if update == "plan_removed" {
                self.remove_plan(field(raw, &["planId", "plan_id", "id"]))
            }
        }
    }
    fn remove_plan(&mut self, id: Option<&str>) {
        self.has_plan_lifecycle = true;
        if id.is_none()
            || id
                == self
                    .canonical_document
                    .as_ref()
                    .and_then(|d| d["id"].as_str())
        {
            self.canonical_document = None
        }
        if id.is_none() || id == self.canonical_plan_id.as_deref() {
            self.canonical_plan = Some(Vec::new());
            self.canonical_plan_id = None
        }
    }
    pub fn snapshot(&self) -> Value {
        let current = if self.open.as_ref().is_some_and(|(k, _, _)| k == "thought") {
            let t = self
                .timeline
                .last()
                .and_then(|v| v["text"].as_str())
                .unwrap_or("");
            if regex::Regex::new(r"\n{2,}\s*$").unwrap().is_match(t) {
                String::new()
            } else {
                regex::Regex::new(r"\n{2,}")
                    .unwrap()
                    .split(t)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .last()
                    .unwrap_or("")
                    .into()
            }
        } else {
            String::new()
        };
        let mut out = json!({"thoughtText":self.thought,"currentThoughtText":current,"assistantText":self.assistant,"tools":self.tools,"plan":self.canonical_plan.as_ref().unwrap_or(&self.plan),"notes":self.notes,"timeline":self.timeline,"hasPlanLifecycle":self.has_plan_lifecycle});
        if let Some(doc) = self
            .canonical_document
            .as_ref()
            .or(self.plan_document.as_ref())
        {
            out["planDocument"] = doc.clone()
        }
        out
    }
}
