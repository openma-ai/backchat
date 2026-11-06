//! OTLP/HTTP JSON and protobuf encodings, matching the official trace-v1 schema.
use serde_json::{Value, json};
fn ns(v: &Value) -> String {
    (v[0].as_u64().unwrap_or(0) as u128 * 1_000_000_000 + v[1].as_u64().unwrap_or(0) as u128)
        .to_string()
}
fn any(v: &Value) -> Value {
    match v {
        Value::String(_) => json!({"stringValue":v}),
        Value::Bool(_) => json!({"boolValue":v}),
        Value::Number(n) => {
            if n.as_f64().is_some_and(|v| v.fract() == 0.) {
                json!({"intValue":v})
            } else {
                json!({"doubleValue":v})
            }
        }
        Value::Array(a) => json!({"arrayValue":{"values":a.iter().map(any).collect::<Vec<_>>()}}),
        _ => json!({}),
    }
}
fn attrs(v: &Value) -> Value {
    json!(
        v.as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| json!({"key":k,"value":any(v)}))
            .collect::<Vec<_>>()
    )
}
pub fn json(spans: &[Value]) -> Value {
    let mut resources: Vec<Value> = vec![];
    for s in spans {
        let resource = json!({"attributes":attrs(&s["resource"]),"droppedAttributesCount":0});
        let ri = resources
            .iter()
            .position(|r| r["resource"] == resource)
            .unwrap_or_else(|| {
                resources.push(json!({"resource":resource,"scopeSpans":[]}));
                resources.len() - 1
            });
        let scopes = resources[ri]["scopeSpans"].as_array_mut().unwrap();
        let si = scopes
            .iter()
            .position(|r| r["scope"]["name"] == s["scope"])
            .unwrap_or_else(|| {
                scopes.push(json!({"scope":{"name":s["scope"]},"spans":[]}));
                scopes.len() - 1
            });
        let mut v = json!({"traceId":s["traceId"],"spanId":s["spanId"],"name":s["name"],"kind":s["kind"].as_u64().unwrap_or(0)+1,"startTimeUnixNano":ns(&s["startTime"]),"endTimeUnixNano":ns(&s["endTime"]),"attributes":attrs(&s["attributes"]),"droppedAttributesCount":0,"events":s["events"].as_array().into_iter().flatten().map(|e|json!({"name":e["name"],"timeUnixNano":ns(&e["time"]),"attributes":attrs(&e["attributes"]),"droppedAttributesCount":0})).collect::<Vec<_>>(),"droppedEventsCount":0,"status":{"code":s["statusCode"]},"links":[],"droppedLinksCount":0,"flags":256+s["traceFlags"].as_u64().unwrap_or(0)+if s["parentRemote"]==true{512}else{0}});
        if let Some(p) = s.get("parentSpanId") {
            v["parentSpanId"] = p.clone()
        }
        scopes[si]["spans"].as_array_mut().unwrap().push(v);
    }
    json!({"resourceSpans":resources})
}
fn var(out: &mut Vec<u8>, mut n: u64) {
    while n >= 128 {
        out.push((n as u8) | 128);
        n >>= 7
    }
    out.push(n as u8)
}
fn data(out: &mut Vec<u8>, field: u64, v: &[u8]) {
    var(out, field << 3 | 2);
    var(out, v.len() as u64);
    out.extend_from_slice(v)
}
fn int(out: &mut Vec<u8>, field: u64, v: u64) {
    var(out, field << 3);
    var(out, v)
}
fn fixed(out: &mut Vec<u8>, field: u64, v: u64) {
    var(out, field << 3 | 1);
    out.extend(v.to_le_bytes())
}
fn string(out: &mut Vec<u8>, field: u64, v: &Value) {
    if let Some(s) = v.as_str() {
        data(out, field, s.as_bytes())
    }
}
fn hex(s: &str) -> Vec<u8> {
    s.as_bytes()
        .chunks(2)
        .filter_map(|b| {
            std::str::from_utf8(b)
                .ok()
                .and_then(|s| u8::from_str_radix(s, 16).ok())
        })
        .collect()
}
fn any_proto(v: &Value) -> Vec<u8> {
    let mut out = vec![];
    if let Some(s) = v.get("stringValue") {
        string(&mut out, 1, s)
    } else if let Some(n) = v["boolValue"].as_bool() {
        int(&mut out, 2, n as u64)
    } else if let Some(n) = v.get("intValue") {
        int(
            &mut out,
            3,
            n.as_i64()
                .unwrap_or_else(|| n.as_f64().unwrap_or(0.) as i64) as u64,
        )
    } else if let Some(n) = v["doubleValue"].as_f64() {
        fixed(&mut out, 4, n.to_bits())
    } else if let Some(a) = v["arrayValue"]["values"].as_array() {
        let mut child = vec![];
        for v in a {
            data(&mut child, 1, &any_proto(v))
        }
        data(&mut out, 5, &child)
    }
    out
}
fn attributes(out: &mut Vec<u8>, field: u64, v: &Value) {
    for kv in v.as_array().into_iter().flatten() {
        let mut child = vec![];
        string(&mut child, 1, &kv["key"]);
        data(&mut child, 2, &any_proto(&kv["value"]));
        data(out, field, &child)
    }
}
pub fn protobuf(request: &Value) -> Vec<u8> {
    let mut out = vec![];
    for r in request["resourceSpans"].as_array().into_iter().flatten() {
        let mut resource = vec![];
        let mut a = vec![];
        attributes(&mut a, 1, &r["resource"]["attributes"]);
        int(&mut a, 2, 0);
        data(&mut resource, 1, &a);
        for scope in r["scopeSpans"].as_array().into_iter().flatten() {
            let mut scopes = vec![];
            let mut i = vec![];
            string(&mut i, 1, &scope["scope"]["name"]);
            data(&mut scopes, 1, &i);
            for s in scope["spans"].as_array().into_iter().flatten() {
                let mut span = vec![];
                for (n, k) in [(1, "traceId"), (2, "spanId"), (4, "parentSpanId")] {
                    if let Some(v) = s[k].as_str() {
                        data(&mut span, n, &hex(v));
                    }
                }
                string(&mut span, 5, &s["name"]);
                int(&mut span, 6, s["kind"].as_u64().unwrap_or(0));
                for (n, k) in [(7, "startTimeUnixNano"), (8, "endTimeUnixNano")] {
                    fixed(
                        &mut span,
                        n,
                        s[k].as_str()
                            .and_then(|s| s.parse::<u128>().ok())
                            .unwrap_or(0) as u64,
                    )
                }
                attributes(&mut span, 9, &s["attributes"]);
                int(&mut span, 10, 0);
                for e in s["events"].as_array().into_iter().flatten() {
                    let mut ev = vec![];
                    fixed(
                        &mut ev,
                        1,
                        e["timeUnixNano"]
                            .as_str()
                            .and_then(|s| s.parse::<u128>().ok())
                            .unwrap_or(0) as u64,
                    );
                    string(&mut ev, 2, &e["name"]);
                    attributes(&mut ev, 3, &e["attributes"]);
                    int(&mut ev, 4, 0);
                    data(&mut span, 11, &ev);
                }
                int(&mut span, 12, 0);
                int(&mut span, 14, 0);
                let mut status = vec![];
                int(&mut status, 3, s["status"]["code"].as_u64().unwrap_or(0));
                data(&mut span, 15, &status);
                var(&mut span, 16 << 3 | 5);
                span.extend((s["flags"].as_u64().unwrap_or(0) as u32).to_le_bytes());
                data(&mut scopes, 2, &span);
            }
            data(&mut resource, 2, &scopes);
        }
        data(&mut out, 1, &resource);
    }
    out
}
