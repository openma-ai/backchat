use serde_json::{Value, json};
use std::collections::HashMap;
fn strv(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}
fn time() -> Value {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    json!([d.as_secs(), d.subsec_nanos()])
}
fn span(name: &str, attributes: Value, parent: Option<&Value>, version: &str) -> Value {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let mut v = json!({"name":name,"scope":"backchat.acp","kind":0,"traceId":parent.and_then(|p|p["traceId"].as_str()).map(str::to_owned).unwrap_or_else(||uuid::Uuid::new_v4().simple().to_string()),"spanId":&id[..16],"traceFlags":parent.map(|p|p["traceFlags"].clone()).unwrap_or(json!(1)),"startTime":time(),"statusCode":0,"attributes":attributes,"events":[],"resource":{"service.name":"backchat-main","service.version":version}});
    if let Some(parent) = parent {
        v["parentSpanId"] = parent["spanId"].clone();
        v["parentRemote"] = parent["remote"].clone();
    }
    v
}
fn finish(mut s: Value, status: u8, reason: Option<&str>, error: Option<&str>) -> Value {
    s["endTime"] = time();
    let a = &s["startTime"];
    let b = &s["endTime"];
    let n = (b[0].as_u64().unwrap() as i128 - a[0].as_u64().unwrap() as i128) * 1_000_000_000
        + b[1].as_i64().unwrap() as i128
        - a[1].as_i64().unwrap() as i128;
    s["duration"] = json!([(n / 1_000_000_000) as u64, (n % 1_000_000_000) as u64]);
    s["statusCode"] = json!(status);
    if let Some(reason) = reason {
        s["attributes"]["openma.end_reason"] = json!(reason)
    }
    if let Some(error) = error {
        s["attributes"]["error.type"] = json!(error)
    }
    s
}
#[derive(Default)]
struct Session {
    agent: String,
    attributes: Value,
    acp: Option<String>,
    ready: bool,
    create: Option<Value>,
    turns: Vec<(String, Value)>,
    tools: Vec<(String, String, Value)>,
}
impl Session {
    fn attrs(&self, id: &str) -> Value {
        let mut v = json!({"gen_ai.conversation.id":id,"gen_ai.agent.name":if self.agent.is_empty(){"unknown"}else{&self.agent}});
        for (k, a) in self.attributes.as_object().into_iter().flatten() {
            v[k] = a.clone()
        }
        if let Some(id) = &self.acp {
            v["openma.acp_session_id"] = json!(id)
        }
        v
    }
    fn end(
        &mut self,
        turn: Option<&str>,
        status: u8,
        reason: Option<&str>,
        error: Option<&str>,
        extra: Value,
    ) -> Vec<Value> {
        let ids = self
            .turns
            .iter()
            .filter(|(id, _)| turn.is_none_or(|t| t == id))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        let mut out = vec![];
        for id in ids {
            let mut i = 0;
            while i < self.tools.len() {
                if self.tools[i].1 == id {
                    out.push(finish(self.tools.remove(i).2, 0, Some("turn ended"), None))
                } else {
                    i += 1
                }
            }
            if let Some(index) = self.turns.iter().position(|(t, _)| *t == id) {
                let mut s = self.turns.remove(index).1;
                for (k, v) in extra.as_object().into_iter().flatten() {
                    s["attributes"][k] = v.clone()
                }
                out.push(finish(s, status, reason, error));
            }
        }
        out
    }
    fn event(&mut self, turn: Option<&str>, name: &str, attributes: Value) {
        if let Some((_, s)) = self
            .turns
            .iter_mut()
            .find(|(id, _)| turn.is_none_or(|t| t == id))
        {
            s["events"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name":name,"time":time(),"attributes":attributes}));
        }
    }
}
#[derive(Default)]
pub struct Observer {
    sessions: HashMap<String, Session>,
    parents: Vec<(String, Value)>,
}
impl Observer {
    pub fn link(&mut self, id: &str, turn: &str, text: &str) {
        let re = regex::Regex::new(r"^00-([0-9a-f]{32})-([0-9a-f]{16})-([0-9a-f]{2})$").unwrap();
        let Some(c) = re.captures(text.trim()) else {
            return;
        };
        if c[1].bytes().all(|b| b == b'0') || c[2].bytes().all(|b| b == b'0') {
            return;
        }
        let key = format!("{id}\0{turn}");
        self.parents.retain(|(k, _)| k != &key);
        self.parents.push((key,json!({"traceId":&c[1],"spanId":&c[2],"traceFlags":u8::from_str_radix(&c[3],16).unwrap()&1,"remote":true})));
        if self.parents.len() > 256 {
            self.parents.remove(0);
        }
    }
    pub fn start(&mut self, id: &str, agent: &str, attributes: Value, version: &str) -> Vec<Value> {
        let s = self.sessions.entry(id.into()).or_default();
        if s.ready {
            return vec![];
        }
        let mut out = vec![];
        if let Some(old) = s.create.take() {
            out.push(finish(old, 0, None, None))
        }
        s.agent = agent.into();
        s.attributes = attributes;
        s.ready = false;
        let mut attrs = s.attrs(id);
        attrs["gen_ai.operation.name"] = json!("create_agent");
        s.create = Some(span("create_agent", attrs, None, version));
        out
    }
    pub fn observe(&mut self, m: &Value, version: &str) -> Vec<Value> {
        let Some(id) = strv(&m["session_id"]) else {
            return vec![];
        };
        let turn = strv(&m["turn_id"]);
        let mut out = vec![];
        let kind = m["type"].as_str().unwrap_or("");
        if kind == "session.prompt_accepted" {
            let Some(turn) = turn else { return out };
            let key = format!("{id}\0{turn}");
            let parent = self
                .parents
                .iter()
                .position(|(k, _)| k == &key)
                .map(|i| self.parents.remove(i).1);
            let s = self.sessions.entry(id.into()).or_default();
            if s.turns.iter().any(|(t, _)| t == turn) {
                return out;
            }
            let mut attrs = s.attrs(id);
            attrs["gen_ai.operation.name"] = json!("invoke_agent");
            attrs["openma.turn_id"] = json!(turn);
            if let Some(text) = m["text"].as_str() {
                attrs["openma.prompt_chars"] = json!(text.encode_utf16().count())
            }
            s.turns.push((
                turn.into(),
                span("invoke_agent", attrs, parent.as_ref(), version),
            ));
            return out;
        }
        if kind == "session.ready" {
            let s = self.sessions.entry(id.into()).or_default();
            s.ready = true;
            if let Some(acp) = strv(&m["acp_session_id"]) {
                s.acp = Some(acp.into())
            }
            if let Some(mut create) = s.create.take() {
                for (k, v) in s.attrs(id).as_object().unwrap() {
                    create["attributes"][k] = v.clone()
                }
                out.push(finish(create, 1, None, None));
            }
            return out;
        }
        if kind == "session.disposed" {
            if let Some(mut s) = self.sessions.remove(id) {
                for (_, _, tool) in s.tools.drain(..) {
                    out.push(finish(tool, 0, Some("disposed"), None))
                }
                out.extend(s.end(None, 0, Some("disposed"), None, Value::Null));
                if let Some(create) = s.create {
                    out.push(finish(create, 0, Some("disposed"), None));
                }
            }
            self.parents
                .retain(|(k, _)| !k.starts_with(&format!("{id}\0")));
            return out;
        }
        if kind == "session.error" {
            let error = strv(&m["code"]).unwrap_or("agent_error");
            if let Some(s) = self.sessions.get_mut(id) {
                if turn.is_some_and(|t| s.turns.iter().any(|(id, _)| id == t)) {
                    return s.end(turn, 2, None, Some(error), Value::Null);
                }
                if let Some(create) = s.create.take() {
                    out.push(finish(create, 2, None, Some(error)));
                    return out;
                }
            }
            let mut attrs = self
                .sessions
                .get(id)
                .map(|s| s.attrs(id))
                .unwrap_or_else(|| json!({"gen_ai.conversation.id":id}));
            attrs["error.type"] = json!(error);
            out.push(finish(
                span("acp.session.error", attrs, None, version),
                2,
                None,
                None,
            ));
            return out;
        }
        let Some(s) = self.sessions.get_mut(id) else {
            return out;
        };
        match kind {
            "session.complete" => {
                let extra = strv(&m["stop_reason"])
                    .map(|r| json!({"gen_ai.response.finish_reasons":[r]}))
                    .unwrap_or(Value::Null);
                out.extend(s.end(turn, 1, None, None, extra));
            }
            "session.cancelled" => out.extend(s.end(turn, 0, Some("cancelled"), None, Value::Null)),
            "session.steering" => {
                let a = m["text"]
                    .as_str()
                    .map(|s| json!({"chars":s.encode_utf16().count()}))
                    .unwrap_or(json!({}));
                s.event(strv(&m["active_turn_id"]).or(turn), "acp.steering", a);
            }
            "session.cancel_requested" => s.event(turn, "acp.cancel_requested", json!({})),
            "session.diagnostic" => {
                if let Some(severity) = strv(&m["diagnostic"]["severity"]) {
                    s.event(turn, "acp.diagnostic", json!({"severity":severity}));
                }
            }
            "session.event" => {
                let Some(turn) = turn else { return out };
                let outer = &m["event"];
                let u = outer
                    .get("update")
                    .filter(|v| v.is_object())
                    .unwrap_or(outer);
                match u["sessionUpdate"].as_str() {
                    Some("tool_call") => {
                        let Some(tool) = strv(&u["toolCallId"]) else {
                            return out;
                        };
                        if !s.tools.iter().any(|(id, _, _)| id == tool) {
                            let mut attrs = s.attrs(id);
                            attrs["gen_ai.operation.name"] = json!("execute_tool");
                            attrs["openma.turn_id"] = json!(turn);
                            attrs["gen_ai.tool.call.id"] = json!(tool);
                            if let Some(name) =
                                strv(&u["_meta"]["claudeCode"]["toolName"]).or(strv(&u["kind"]))
                            {
                                attrs["gen_ai.tool.name"] = json!(name)
                            }
                            if let Some(kind) = strv(&u["kind"]) {
                                attrs["openma.acp.tool_kind"] = json!(kind)
                            }
                            let parent = s.turns.iter().find(|(id, _)| id == turn).map(|(_, s)| s);
                            s.tools.push((
                                tool.into(),
                                turn.into(),
                                span("execute_tool", attrs, parent, version),
                            ));
                        }
                        if matches!(u["status"].as_str(), Some("completed" | "failed")) {
                            if let Some(i) = s.tools.iter().position(|(id, _, _)| id == tool) {
                                let ok = u["status"] == "completed";
                                out.push(finish(
                                    s.tools.remove(i).2,
                                    if ok { 1 } else { 2 },
                                    None,
                                    (!ok).then_some("tool_failed"),
                                ));
                            }
                        }
                    }
                    Some("tool_call_update") => {
                        if matches!(u["status"].as_str(), Some("completed" | "failed")) {
                            if let Some(i) = s
                                .tools
                                .iter()
                                .position(|(id, _, _)| Some(id.as_str()) == strv(&u["toolCallId"]))
                            {
                                let ok = u["status"] == "completed";
                                out.push(finish(
                                    s.tools.remove(i).2,
                                    if ok { 1 } else { 2 },
                                    None,
                                    (!ok).then_some("tool_failed"),
                                ));
                            }
                        }
                    }
                    Some("plan") => s.event(
                        Some(turn),
                        "acp.plan",
                        json!({"entries":u["entries"].as_array().map(Vec::len).unwrap_or(0)}),
                    ),
                    Some("usage_update") => {
                        if let Some((_, span)) = s.turns.iter_mut().find(|(id, _)| id == turn) {
                            for (k, v) in [
                                ("openma.acp.context_used", &u["used"]),
                                ("openma.acp.context_size", &u["size"]),
                                ("openma.acp.cost_amount", &u["cost"]["amount"]),
                            ] {
                                if v.is_number() {
                                    span["attributes"][k] = v.clone();
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_acp_span_observer() {
        let cases: Value =
            serde_json::from_str(include_str!("../../../../fixtures/telemetry-observer.json"))
                .unwrap();
        for (i, c) in cases.as_array().unwrap().iter().enumerate() {
            let mut o = Observer::default();
            let mut spans = vec![];
            for a in c["actions"].as_array().unwrap() {
                spans.extend(if a["kind"] == "start" {
                    o.start(
                        a["id"].as_str().unwrap(),
                        a["agent"].as_str().unwrap(),
                        a["attributes"].clone(),
                        "test",
                    )
                } else {
                    o.observe(&a["message"], "test")
                })
            }
            let actual=spans.iter().map(|s|json!({"name":s["name"],"kind":s["kind"],"attributes":s["attributes"],"events":s["events"].as_array().unwrap().iter().map(|e|json!({"name":e["name"],"attributes":e["attributes"]})).collect::<Vec<_>>(),"statusCode":s["statusCode"]})).collect::<Vec<_>>();
            assert_eq!(json!(actual), c["expected"], "case {i}")
        }
    }
}
