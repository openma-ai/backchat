//! Source-compatible local span summaries and explicitly opted-in OTLP export.
mod observer;
pub mod frames;
pub mod wire;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, mpsc},
    time::Duration,
};
pub const ENABLE: &str = "BACKCHAT_ENABLE_TELEMETRY";
const KEYS: [&str; 8] = [
    "OTEL_SDK_DISABLED",
    "OTEL_TRACES_EXPORTER",
    "OTEL_EXPORTER_OTLP_PROTOCOL",
    "OTEL_EXPORTER_OTLP_TRACES_PROTOCOL",
    "OTEL_EXPORTER_OTLP_ENDPOINT",
    "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
    "OTEL_EXPORTER_OTLP_HEADERS",
    "OTEL_EXPORTER_OTLP_TRACES_HEADERS",
];
fn decode_uri(s: &str) -> Option<String> {
    let mut out = vec![];
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if i + 2 >= b.len() {
                return None;
            }
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3
        } else {
            out.push(b[i]);
            i += 1
        }
    }
    String::from_utf8(out).ok()
}
pub fn headers(raw: &str) -> Value {
    let mut out = json!({});
    for entry in raw.split(',') {
        let Some((key, value)) = entry.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        if let Some(value) = decode_uri(value.trim()) {
            out[key] = json!(value)
        }
    }
    out
}
pub fn resolve(env: &Value, settings: &Value) -> Value {
    let mut values = json!({});
    let mut sources = json!({});
    for key in std::iter::once(ENABLE).chain(KEYS) {
        if let Some(v) = settings.get(key) {
            let s = v.as_str().unwrap_or("").trim();
            if !s.is_empty() {
                values[key] = json!(s)
            }
            sources[key] = json!("settings");
        } else {
            let s = env[key].as_str().unwrap_or("").trim();
            if !s.is_empty() {
                values[key] = json!(s)
            }
            sources[key] = json!(if s.is_empty() { "default" } else { "env" });
        }
    }
    let off = |reason: &str| json!({"enabled":false,"reason":reason,"sources":sources});
    if !matches!(
        values[ENABLE]
            .as_str()
            .unwrap_or("")
            .to_lowercase()
            .as_str(),
        "1" | "true"
    ) {
        return off("telemetry_disabled");
    }
    if values["OTEL_SDK_DISABLED"]
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("true"))
    {
        return off("sdk_disabled");
    }
    let exporters = values["OTEL_TRACES_EXPORTER"]
        .as_str()
        .unwrap_or("otlp")
        .split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    if exporters.iter().all(|s| s == "none") {
        return off("exporter_none");
    }
    if !exporters.iter().any(|s| s == "otlp") {
        return off("unsupported_exporter");
    }
    let protocol = values["OTEL_EXPORTER_OTLP_TRACES_PROTOCOL"]
        .as_str()
        .or(values["OTEL_EXPORTER_OTLP_PROTOCOL"].as_str())
        .unwrap_or("http/protobuf");
    if !matches!(protocol, "http/protobuf" | "http/json") {
        return off("unsupported_protocol");
    }
    let endpoint = values["OTEL_EXPORTER_OTLP_TRACES_ENDPOINT"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| {
            format!(
                "{}/v1/traces",
                values["OTEL_EXPORTER_OTLP_ENDPOINT"]
                    .as_str()
                    .unwrap_or("http://localhost:4318")
                    .trim_end_matches('/')
            )
        });
    if !url::Url::parse(&endpoint).is_ok_and(|u| matches!(u.scheme(), "http" | "https")) {
        return off("invalid_endpoint");
    }
    let mut h = headers(values["OTEL_EXPORTER_OTLP_HEADERS"].as_str().unwrap_or(""));
    for (k, v) in headers(
        values["OTEL_EXPORTER_OTLP_TRACES_HEADERS"]
            .as_str()
            .unwrap_or(""),
    )
    .as_object()
    .unwrap()
    {
        h[k] = v.clone();
    }
    json!({"enabled":true,"endpoint":endpoint,"protocol":protocol,"headers":h,"sources":sources})
}
pub fn describe(v: &Value) -> Value {
    if v["enabled"] == true {
        json!({"exporting":true,"endpoint":v["endpoint"],"protocol":v["protocol"]})
    } else {
        json!({"exporting":false,"reason":v["reason"]})
    }
}
fn slice(s: &str, n: usize) -> String {
    let units = s.encode_utf16().take(n).collect::<Vec<_>>();
    String::from_utf16_lossy(&units)
}
fn time(v: &Value) -> Option<(u64, u64)> {
    let a = v.as_array().filter(|a| a.len() == 2)?;
    let seconds = a[0].as_u64().filter(|n| *n <= 9007199254740991)?;
    let nanos = a[1].as_u64().filter(|n| *n < 1_000_000_000)?;
    Some((seconds, nanos))
}
fn attrs(v: &Value) -> Value {
    let mut out = json!({});
    for (k, v) in v.as_object().into_iter().flatten() {
        if out.as_object().unwrap().len() >= 64 {
            break;
        }
        if k.is_empty() || k.encode_utf16().count() > 128 {
            continue;
        }
        let scalar = |v: &Value| match v {
            Value::String(s) => Some(json!(slice(s, 512))),
            Value::Bool(_) | Value::Number(_) => Some(v.clone()),
            _ => None,
        };
        let value = if let Some(a) = v.as_array() {
            Some(json!(a.iter().filter_map(scalar).collect::<Vec<_>>()))
        } else {
            scalar(v)
        };
        if let Some(v) = value {
            out[k] = v
        }
    }
    out
}
pub fn decode(batch: &Value, version: &str) -> Vec<Value> {
    batch.as_array().into_iter().flatten().take(512).filter_map(|raw|{let name=raw["name"].as_str().filter(|s|!s.is_empty())?;let scope=raw["scope"].as_str().filter(|s|!s.is_empty())?;let valid=|v:&Value,n|v.as_str().is_some_and(|s|s.len()==n&&s.bytes().all(|c|c.is_ascii_digit()||(b'a'..=b'f').contains(&c)));if !valid(&raw["traceId"],32)||!valid(&raw["spanId"],16){return None}let start=time(&raw["startTime"])?;let end=time(&raw["endTime"])?;if end<start{return None}let duration=((end.0-start.0)as i128*1_000_000_000+end.1 as i128-start.1 as i128)as u128;let events=raw["events"].as_array().into_iter().flatten().take(32).filter_map(|e|{let name=e["name"].as_str().filter(|s|!s.is_empty())?;time(&e["time"])?;Some(json!({"name":slice(name,128),"time":e["time"],"attributes":attrs(&e["attributes"])}))}).collect::<Vec<_>>();let mut resource=json!({"service.name":"backchat-renderer"});if !version.is_empty(){resource["service.version"]=json!(version)}let mut v=json!({"name":slice(name,128),"scope":slice(scope,128),"kind":raw["kind"].as_u64().filter(|n|*n<=4).unwrap_or(0),"traceId":raw["traceId"],"spanId":raw["spanId"],"traceFlags":if raw["traceFlags"]==1{1}else{0},"startTime":raw["startTime"],"endTime":raw["endTime"],"duration":[(duration/1_000_000_000)as u64,(duration%1_000_000_000)as u64],"statusCode":raw["statusCode"].as_u64().filter(|n|*n==1||*n==2).unwrap_or(0),"attributes":attrs(&raw["attributes"]),"events":events,"resource":resource});if valid(&raw["parentSpanId"],16){v["parentSpanId"]=raw["parentSpanId"].clone();}Some(v)}).collect()
}
pub fn summary(s: &Value) -> Value {
    let millis =
        |v: &Value| v[0].as_f64().unwrap_or(0.) * 1000. + v[1].as_f64().unwrap_or(0.) / 1_000_000.;
    let mut v = json!({"name":s["name"],"scope":s["scope"],"trace_id":s["traceId"],"span_id":s["spanId"],"traceparent":format!("00-{}-{}-{}",s["traceId"].as_str().unwrap_or(""),s["spanId"].as_str().unwrap_or(""),if s["traceFlags"]==1{"01"}else{"00"}),"start_ms":millis(&s["startTime"]).round()as i64,"duration_ms":(millis(&s["duration"])*1000.).round()/1000.,"status":match s["statusCode"].as_u64(){Some(1)=>"ok",Some(2)=>"error",_=>"unset"},"attributes":s["attributes"]});
    if let Some(p) = s.get("parentSpanId") {
        v["parent_span_id"] = p.clone()
    }
    if let Some(events) = s["events"].as_array().filter(|a| !a.is_empty()) {
        v["events"] = json!(
            events
                .iter()
                .map(|e| json!({"name":e["name"],"attributes":e["attributes"]}))
                .collect::<Vec<_>>()
        )
    }
    v
}
enum Command {
    Span(Value),
    Config(Value),
    Flush(mpsc::Sender<()>),
}
pub struct Telemetry {
    tx: mpsc::Sender<Command>,
    pub log: Arc<crate::diagnostics::Diagnostics>,
    env: Value,
    version: String,
    observer: Mutex<observer::Observer>,
}
fn registry() -> &'static Mutex<HashMap<PathBuf, Arc<Telemetry>>> {
    static ALL: OnceLock<Mutex<HashMap<PathBuf, Arc<Telemetry>>>> = OnceLock::new();
    ALL.get_or_init(Default::default)
}
pub fn apply_for_root(root: &Path, settings: &Value) {
    let t = registry().lock().unwrap().get(root).cloned();
    if let Some(t) = t {
        t.apply_settings(settings)
    }
}
pub fn flush_all() {
    let all = registry()
        .lock()
        .unwrap()
        .values()
        .cloned()
        .collect::<Vec<_>>();
    let waits = all
        .iter()
        .map(|t| {
            let (tx, rx) = mpsc::channel();
            let _ = t.tx.send(Command::Flush(tx));
            rx
        })
        .collect::<Vec<_>>();
    let until = std::time::Instant::now() + Duration::from_secs(2);
    for rx in waits {
        let Some(left) = until.checked_duration_since(std::time::Instant::now()) else {
            break;
        };
        let _ = rx.recv_timeout(left);
    }
    for t in all {
        t.log.flush();
    }
}
impl Telemetry {
    pub fn new(root: &Path, version: &str, env: Value, settings: Value) -> Arc<Self> {
        let log = crate::diagnostics::Diagnostics::shared(root);
        let (tx, rx) = mpsc::channel();
        let logger = log.clone();
        std::thread::spawn(move || {
            let mut resolution = json!({"enabled":false});
            let mut batch = vec![];
            let client = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .ok();
            loop {
                match rx.recv_timeout(Duration::from_secs(5)) {
                    Ok(Command::Span(span)) => {
                        if resolution["enabled"] == true && batch.len() < 2048 {
                            batch.push(span)
                        }
                        if batch.len() >= 512 {
                            export(&client, &resolution, &mut batch, &logger);
                        }
                    }
                    Ok(Command::Config(next)) => {
                        if next != resolution {
                            export(&client, &resolution, &mut batch, &logger);
                            resolution = next;
                            logger.record("app.telemetry", describe(&resolution), "info", "main");
                        }
                    }
                    Ok(Command::Flush(done)) => {
                        export(&client, &resolution, &mut batch, &logger);
                        logger.flush();
                        let _ = done.send(());
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        export(&client, &resolution, &mut batch, &logger)
                    }
                    Err(_) => {
                        export(&client, &resolution, &mut batch, &logger);
                        break;
                    }
                }
            }
        });
        let t = Arc::new(Self {
            tx,
            log,
            env,
            version: version.into(),
            observer: Mutex::new(observer::Observer::default()),
        });
        t.apply_settings(&settings);
        t
    }
    pub fn shared(root: &Path, version: &str) -> Arc<Self> {
        let mut all = registry().lock().unwrap();
        all.entry(root.into())
            .or_insert_with(|| {
                let settings = crate::settings::SettingsStore::open(root)
                    .map(|s| s.current()["telemetry"].clone())
                    .unwrap_or(Value::Null);
                Self::new(
                    root,
                    version,
                    json!(std::env::vars().collect::<HashMap<_, _>>()),
                    settings,
                )
            })
            .clone()
    }
    pub fn apply_settings(&self, settings: &Value) {
        let _ = self.tx.send(Command::Config(resolve(&self.env, settings)));
    }
    pub fn ingest(&self, batch: &Value) -> usize {
        let spans = decode(batch, &self.version);
        let n = spans.len();
        for s in spans {
            self.record(s)
        }
        n
    }
    fn record(&self, s: Value) {
        let summary = summary(&s);
        self.log.record(
            "span.end",
            summary,
            if s["statusCode"] == 2 { "warn" } else { "info" },
            if s["resource"]["service.name"] == "backchat-renderer" {
                "renderer"
            } else {
                "main"
            },
        );
        let _ = self.tx.send(Command::Span(s));
    }
    pub fn session_starting(&self, id: &str, agent: &str, attributes: Value) {
        let spans = self
            .observer
            .lock()
            .unwrap()
            .start(id, agent, attributes, &self.version);
        for s in spans {
            self.record(s)
        }
    }
    pub fn link_turn(&self, id: &str, turn: &str, traceparent: &str) {
        self.observer.lock().unwrap().link(id, turn, traceparent)
    }
    pub fn observe(&self, message: &Value) {
        let spans = self
            .observer
            .lock()
            .unwrap()
            .observe(message, &self.version);
        for s in spans {
            self.record(s)
        }
    }
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        let _ = self.tx.send(Command::Flush(tx));
        let _ = rx.recv_timeout(Duration::from_secs(15));
    }
}
fn export(
    client: &Option<reqwest::blocking::Client>,
    resolution: &Value,
    batch: &mut Vec<Value>,
    log: &crate::diagnostics::Diagnostics,
) {
    if batch.is_empty() {
        return;
    }
    let spans = std::mem::take(batch);
    let Some(client) = client else { return };
    if resolution["enabled"] != true {
        return;
    }
    let json = wire::json(&spans);
    let protobuf = resolution["protocol"] == "http/protobuf";
    let body = if protobuf {
        wire::protobuf(&json)
    } else {
        serde_json::to_vec(&json).unwrap_or_default()
    };
    let endpoint = resolution["endpoint"].as_str().unwrap_or("");
    for attempt in 0..3 {
        let mut request = client
            .post(endpoint)
            .header(
                "content-type",
                if protobuf {
                    "application/x-protobuf"
                } else {
                    "application/json"
                },
            )
            .body(body.clone());
        for (k, v) in resolution["headers"].as_object().into_iter().flatten() {
            if let Some(v) = v.as_str() {
                request = request.header(k, v)
            }
        }
        match request.send() {
            Ok(r) if r.status().is_success() => return,
            Ok(r) if matches!(r.status().as_u16(), 429 | 502 | 503 | 504) && attempt < 2 => {}
            Err(_) if attempt < 2 => {}
            _ => {
                log.record(
                    "app.telemetry_export_error",
                    json!({"message":"OTLP trace export failed"}),
                    "warn",
                    "main",
                );
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(100 * (1 << attempt)));
    }
}

impl Telemetry {
    pub fn runtime_command(&self, c: &crate::runtime::Command) {
        use crate::runtime::Command;
        match c{Command::Start(start)=>self.session_starting(&start.local_id,"unknown",json!({"backchat.acp.resumed":start.acp_session_id.is_some(),"backchat.acp.forked":false})),Command::StartConfigured{start,options}=>self.session_starting(&start.local_id,options.agent_id.as_deref().unwrap_or("unknown"),json!({"backchat.acp.resumed":start.acp_session_id.is_some(),"backchat.acp.forked":options.fork_from_session_id.is_some()})),Command::Close{local_id}=>self.observe(&json!({"type":"session.disposed","session_id":local_id})),_=>{}}
    }
    pub fn runtime_event(&self, e: &crate::runtime::Event) {
        use crate::runtime::Event;
        let Some(id) = e.local_id() else { return };
        let m = match e {
            Event::SessionReady { session_id, .. } => {
                json!({"type":"session.ready","session_id":id,"acp_session_id":session_id})
            }
            Event::TurnStarted {
                turn_id, prompt, ..
            } => {
                json!({"type":"session.prompt_accepted","session_id":id,"turn_id":turn_id,"text":prompt.iter().filter_map(|p|p["text"].as_str()).collect::<Vec<_>>().join("\n")})
            }
            Event::Update {
                turn_id, params, ..
            } => json!({"type":"session.event","session_id":id,"turn_id":turn_id,"event":params}),
            Event::TurnComplete {
                turn_id, result, ..
            } => {
                json!({"type":if result["stopReason"]=="cancelled"{"session.cancelled"}else{"session.complete"},"session_id":id,"turn_id":turn_id,"stop_reason":result["stopReason"]})
            }
            Event::Steering {
                turn_id,
                active_turn_id,
                prompt,
                ..
            } => {
                json!({"type":"session.steering","session_id":id,"turn_id":turn_id,"active_turn_id":active_turn_id,"text":prompt.iter().filter_map(|p|p["text"].as_str()).collect::<Vec<_>>().join("\n")})
            }
            Event::CancelRequested { turn_id, .. } => {
                json!({"type":"session.cancel_requested","session_id":id,"turn_id":turn_id})
            }
            Event::Error { turn_id, error, .. } => {
                json!({"type":"session.error","session_id":id,"turn_id":turn_id,"code":error["code"]})
            }
            Event::Exited { .. } => json!({"type":"session.disposed","session_id":id}),
            _ => return,
        };
        self.observe(&m)
    }
}

pub struct ActionTrace {
    telemetry: Arc<Telemetry>,
    span: Option<Value>,
}
impl ActionTrace {
    pub fn traceparent(&self) -> String {
        let s = self.span.as_ref().unwrap();
        format!(
            "00-{}-{}-01",
            s["traceId"].as_str().unwrap(),
            s["spanId"].as_str().unwrap()
        )
    }
    pub fn failed(&mut self, kind: &str) {
        if let Some(s) = self.span.as_mut() {
            s["statusCode"] = json!(2);
            s["attributes"]["exception.type"] = json!(kind)
        }
    }
}
impl Drop for ActionTrace {
    fn drop(&mut self) {
        if let Some(mut s) = self.span.take() {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default();
            s["endTime"] = json!([now.as_secs(), now.subsec_nanos()]);
            let start = s["startTime"][0].as_u64().unwrap() as u128 * 1_000_000_000
                + s["startTime"][1].as_u64().unwrap() as u128;
            let n = now.as_nanos().saturating_sub(start);
            s["duration"] = json!([(n / 1_000_000_000) as u64, (n % 1_000_000_000) as u64]);
            self.telemetry.record(s);
        }
    }
}
impl Telemetry {
    fn action(self: &Arc<Self>, action: &str, mut attrs: Value) -> ActionTrace {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        attrs["backchat.ui.action"] = json!(action);
        ActionTrace {
            telemetry: self.clone(),
            span: Some(
                json!({"name":format!("ui.{action}"),"scope":"backchat.renderer","kind":0,"traceId":uuid::Uuid::new_v4().simple().to_string(),"spanId":&uuid::Uuid::new_v4().simple().to_string()[..16],"traceFlags":1,"startTime":[now.as_secs(),now.subsec_nanos()],"statusCode":0,"attributes":attrs,"events":[],"resource":{"service.name":"backchat-renderer","service.version":self.version}}),
            ),
        }
    }
    pub fn prompt_action(self: &Arc<Self>, chars: usize, retry: bool) -> ActionTrace {
        self.action(
            "prompt.send",
            json!({"backchat.prompt.chars":chars,"backchat.prompt.retry":retry}),
        )
    }
    pub fn cancel_action(self: &Arc<Self>, session: &str, turn: Option<&str>) -> ActionTrace {
        self.action("turn.cancel",json!({"backchat.cancel.session_id":session,"backchat.cancel.turn_id":turn.unwrap_or(""),"backchat.cancel.result":if turn.is_some(){"targeted"}else{"no_target"}}))
    }
}
impl Telemetry {
    pub fn startup(self: &Arc<Self>) -> ActionTrace {
        let mut span = self.action("startup", json!({}));
        span.span.as_mut().unwrap()["attributes"] = json!({});
        span
    }
    pub fn uncaught_error(self: &Arc<Self>, source: &str, kind: &str) {
        let mut span = self.action(
            "error",
            json!({"backchat.ui.error.source":source,"exception.type":kind}),
        );
        let v = span.span.as_mut().unwrap();
        v["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("backchat.ui.action");
        v["statusCode"] = json!(2);
    }
}

pub fn uncaught_for_root(root: &Path) {
    let t = registry()
        .try_lock()
        .ok()
        .and_then(|all| all.get(root).cloned());
    if let Some(t) = t {
        t.uncaught_error("error", "Panic");
        t.flush();
    }
}
