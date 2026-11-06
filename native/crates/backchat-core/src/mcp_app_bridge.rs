//! Rust host-side MCP Apps UI protocol, matching the original AppBridge callbacks.
use serde_json::{Value, json};
pub const DISPLAY_MODES: [&str; 3] = ["inline", "fullscreen", "pip"];
pub fn height(value: Option<f64>) -> f64 {
    value
        .filter(|v| v.is_finite())
        .unwrap_or(360.)
        .ceil()
        .clamp(160., 720.)
}
pub fn negotiate(host: &[String], app: Option<&[Value]>) -> Vec<String> {
    host.iter()
        .filter(|m| {
            app.map(|a| a.iter().any(|v| v == m.as_str()))
                .unwrap_or(m.as_str() == "inline")
        })
        .cloned()
        .collect()
}
pub fn display(requested: &str, current: &str, modes: &[String]) -> String {
    if modes.iter().any(|m| m == requested) {
        requested
    } else {
        current
    }
    .into()
}
pub fn allow(permissions: &Value) -> String {
    [
        ("camera", "camera"),
        ("microphone", "microphone"),
        ("geolocation", "geolocation"),
        ("clipboardWrite", "clipboard-write"),
    ]
    .into_iter()
    .filter(|(field, _)| truthy(&permissions[field]))
    .map(|(_, name)| name)
    .collect::<Vec<_>>()
    .join("; ")
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.),
        _ => true,
    }
}
pub fn arguments(value: &Value) -> Value {
    if value.is_object() {
        value.clone()
    } else {
        json!({})
    }
}
pub fn tool_result(value: Option<&Value>, failed: bool) -> Value {
    if let Some(v) = value.filter(|v| v.is_object() && v["content"].is_array()) {
        return v.clone();
    }
    let text = value
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| value.unwrap_or(&Value::Null).to_string());
    let mut result = json!({"content":[{"type":"text","text":text}]});
    if failed {
        result["isError"] = json!(true)
    }
    result
}
pub fn tool_resource(tool: &Value) -> Option<String> {
    crate::mcp_apps::resource_uri(&json!({"_meta":tool["meta"]})).map(str::to_owned)
}
pub fn resolve_input(tool: &Value) -> Option<Value> {
    let uri = tool_resource(tool)?;
    let mut input = json!({"resource_uri":uri});
    for (key, field) in [("tool_name", "toolName"), ("tool_title", "title")] {
        if let Some(v) = tool.get(field) {
            input[key] = v.clone()
        }
    }
    for key in ["mcp_server_name", "mcpServerName", "server_id", "serverId"] {
        if let Some(s) = tool["meta"][key].as_str().filter(|s| !s.is_empty()) {
            input["server_hint"] = json!(s);
            break;
        }
    }
    Some(input)
}
#[derive(Debug, Clone)]
pub enum Effect {
    Send(Value),
    Server {
        request: Value,
        method: String,
        params: Value,
    },
    OpenLink {
        request: Value,
        url: String,
    },
    Message {
        request: Value,
        text: String,
    },
    Size(f64),
    Mode(String),
    Dismiss,
    TeardownComplete,
    Log(Value),
}
pub struct Bridge {
    pub initialized: bool,
    pub app_capabilities: Value,
    pub modes: Vec<String>,
    pub context: Value,
    pub tool: Value,
    meta: Value,
    last_result: Option<String>,
    next_id: u64,
    teardown_id: Option<Value>,
}
impl Bridge {
    pub fn new(meta: Value, context: Value, tool: Value) -> Self {
        Self {
            initialized: false,
            app_capabilities: Value::Null,
            modes: vec!["inline".into()],
            context,
            tool,
            meta,
            last_result: None,
            next_id: 0,
            teardown_id: None,
        }
    }
    pub fn receive(&mut self, message: &Value) -> Vec<Effect> {
        if self.teardown_id.is_some()
            && message.get("id") == self.teardown_id.as_ref()
            && (message.get("result").is_some() || message.get("error").is_some())
        {
            self.teardown_id = None;
            return vec![Effect::TeardownComplete];
        }
        let id = message.get("id").cloned();
        let params = &message["params"];
        let method = message["method"].as_str().unwrap_or("");
        let reply = |result: Value| {
            id.as_ref()
                .map(|id| Effect::Send(json!({"jsonrpc":"2.0","id":id,"result":result})))
                .into_iter()
                .collect::<Vec<_>>()
        };
        match method {
            "ui/initialize" => {
                self.app_capabilities = params["appCapabilities"].clone();
                let mut sandbox = json!({});
                for key in ["permissions", "csp"] {
                    if let Some(v) = self.meta.get(key) {
                        sandbox[key] = v.clone()
                    }
                }
                reply(
                    json!({"protocolVersion":"2026-01-26","hostCapabilities":{"openLinks":{},"serverTools":{},"serverResources":{},"logging":{},"sandbox":sandbox,"message":{"text":{}}},"hostInfo":{"name":"Backchat","version":"0.0.1"},"hostContext":self.context}),
                )
            }
            "ui/notifications/initialized" => {
                self.initialized = true;
                self.modes = negotiate(
                    &DISPLAY_MODES.map(str::to_owned),
                    self.app_capabilities["availableDisplayModes"]
                        .as_array()
                        .map(Vec::as_slice),
                );
                let mut out = vec![Effect::Send(notification(
                    "ui/notifications/tool-input",
                    json!({"arguments":arguments(&self.tool["rawInput"])}),
                ))];
                if let Some(value) = self.tool.get("rawOutput") {
                    let result = tool_result(Some(value), self.tool["status"] == "failed");
                    self.last_result = Some(result.to_string());
                    out.push(Effect::Send(notification(
                        "ui/notifications/tool-result",
                        result,
                    )));
                }
                out
            }
            "ping" => reply(json!({})),
            "tools/call"
            | "resources/list"
            | "resources/templates/list"
            | "resources/read"
            | "prompts/list" => id
                .map(|id| {
                    vec![Effect::Server {
                        request: id,
                        method: method.into(),
                        params: arguments(params),
                    }]
                })
                .unwrap_or_default(),
            "ui/open-link" => {
                if let Some(url) = params["url"].as_str().filter(|s| {
                    s.to_ascii_lowercase().starts_with("http://")
                        || s.to_ascii_lowercase().starts_with("https://")
                }) {
                    id.map(|id| {
                        vec![Effect::OpenLink {
                            request: id,
                            url: url.into(),
                        }]
                    })
                    .unwrap_or_default()
                } else {
                    reply(json!({"isError":true}))
                }
            }
            "ui/message" => {
                let text = params["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|v| v["type"] == "text")
                    .filter_map(|v| v["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
                    .trim()
                    .to_string();
                if text.is_empty() {
                    reply(json!({"isError":true}))
                } else {
                    id.map(|id| vec![Effect::Message { request: id, text }])
                        .unwrap_or_default()
                }
            }
            "ui/notifications/size-changed" => params["height"]
                .as_f64()
                .map(|n| vec![Effect::Size(height(Some(n)))])
                .unwrap_or_default(),
            "ui/request-display-mode" => {
                let mode = display(
                    params["mode"].as_str().unwrap_or(""),
                    self.context["displayMode"].as_str().unwrap_or("inline"),
                    &self.modes,
                );
                let mut out = reply(json!({"mode":mode}));
                out.push(Effect::Mode(mode));
                out
            }
            "ui/notifications/request-teardown" => vec![Effect::Dismiss],
            "notifications/message" => vec![Effect::Log(params.clone())],
            _ => id
                .filter(|_| message.get("method").is_some())
                .map(|id| vec![Effect::Send(error(id, -32601, "Method not found"))])
                .unwrap_or_default(),
        }
    }
    pub fn update_tool(&mut self, tool: Value) -> Option<Value> {
        self.tool = tool;
        if !self.initialized {
            return None;
        }
        let result = tool_result(
            Some(self.tool.get("rawOutput")?),
            self.tool["status"] == "failed",
        );
        let serialized = result.to_string();
        if self.last_result.as_ref() == Some(&serialized) {
            return None;
        }
        self.last_result = Some(serialized);
        Some(notification("ui/notifications/tool-result", result))
    }
    pub fn update_context(&mut self, context: Value) -> Option<Value> {
        let mut changed = json!({});
        for (k, v) in context.as_object().into_iter().flatten() {
            if self.context.get(k) != Some(v) {
                changed[k] = v.clone()
            }
        }
        if changed.as_object().is_none_or(|v| v.is_empty()) {
            return None;
        }
        self.context = context;
        self.initialized
            .then(|| notification("ui/notifications/host-context-changed", changed))
    }
    pub fn teardown(&mut self) -> Option<Value> {
        if !self.initialized {
            return None;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.teardown_id = Some(json!(id));
        Some(json!({"jsonrpc":"2.0","id":id,"method":"ui/resource-teardown","params":{}}))
    }
}
pub fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","method":method,"params":params})
}
pub fn result(id: Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
pub fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct PipRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
pub fn constrain(rect: PipRect, width: f64, height: f64) -> PipRect {
    let aw = (width - 32.).max(0.);
    let ah = (height - 32.).max(0.);
    let w = rect.width.clamp(320f64.min(aw), aw);
    let h = rect.height.clamp(220f64.min(ah), ah);
    PipRect {
        x: clamp(rect.x, 16., width - 16. - w),
        y: clamp(rect.y, 16., height - 16. - h),
        width: w,
        height: h,
    }
}
fn clamp(v: f64, min: f64, max: f64) -> f64 {
    v.max(min).min(max.max(min))
}
pub fn initial(width: f64, height: f64) -> PipRect {
    let w = 480f64.min((width - 32.).max(0.));
    let h = 360f64.min((height - 32.).max(0.));
    constrain(
        PipRect {
            x: width - 16. - w,
            y: height - 16. - h,
            width: w,
            height: h,
        },
        width,
        height,
    )
}
pub fn move_pip(mut rect: PipRect, dx: f64, dy: f64, width: f64, height: f64) -> PipRect {
    rect.x += dx;
    rect.y += dy;
    constrain(rect, width, height)
}
pub fn resize_pip(rect: PipRect, edge: &str, dx: f64, dy: f64, width: f64, height: f64) -> PipRect {
    let (mut left, mut top, mut right, mut bottom) =
        (rect.x, rect.y, rect.x + rect.width, rect.y + rect.height);
    let minw = 320f64.min((width - 32.).max(0.));
    let minh = 220f64.min((height - 32.).max(0.));
    if edge.contains("west") {
        left = clamp(left + dx, 16., right - minw)
    } else if edge.contains("east") {
        right = clamp(right + dx, left + minw, width - 16.)
    }
    if edge.contains("north") {
        top = clamp(top + dy, 16., bottom - minh)
    } else if edge.contains("south") {
        bottom = clamp(bottom + dy, top + minh, height - 16.)
    }
    constrain(
        PipRect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        },
        width,
        height,
    )
}
