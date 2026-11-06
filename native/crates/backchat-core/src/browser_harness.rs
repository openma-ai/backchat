//! Task-scoped HTTP MCP transport. Tools dispatch to the owning GPUI window;
//! page rendering and execution remain in the isolated Chromium process.
use anyhow::{Context, Result};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::Method,
    response::Response,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak, mpsc},
    time::Duration,
};
use tokio::sync::oneshot;

pub struct BrowserRequest {
    pub task: String,
    pub name: String,
    pub arguments: Value,
    pub reply: oneshot::Sender<std::result::Result<Value, String>>,
}
struct Shared {
    token: String,
    windows: Mutex<HashMap<String, mpsc::Sender<BrowserRequest>>>,
    owners: Mutex<HashMap<String, String>>,
}
struct Inner {
    shared: Arc<Shared>,
    url: String,
    stop: Mutex<Option<oneshot::Sender<()>>>,
}
impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.get_mut().unwrap().take() {
            let _ = stop.send(());
        }
    }
}
#[derive(Clone)]
pub struct BrowserHarness {
    inner: Arc<Inner>,
}
pub struct BrowserSubscription {
    harness: BrowserHarness,
    id: String,
    rx: mpsc::Receiver<BrowserRequest>,
}
impl BrowserSubscription {
    pub fn claim(&self, task: &str) {
        self.harness
            .inner
            .shared
            .owners
            .lock()
            .unwrap()
            .insert(task.into(), self.id.clone());
    }
    pub fn try_recv(&self) -> Option<BrowserRequest> {
        self.rx.try_recv().ok()
    }
}
impl Drop for BrowserSubscription {
    fn drop(&mut self) {
        self.harness
            .inner
            .shared
            .windows
            .lock()
            .unwrap()
            .remove(&self.id);
        self.harness
            .inner
            .shared
            .owners
            .lock()
            .unwrap()
            .retain(|_, owner| owner != &self.id);
    }
}
impl BrowserHarness {
    pub fn shared(root: &Path) -> Result<Self> {
        static SERVERS: OnceLock<Mutex<HashMap<PathBuf, Weak<Inner>>>> = OnceLock::new();
        std::fs::create_dir_all(root)?;
        let key = root.canonicalize()?;
        let mut servers = SERVERS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap();
        if let Some(inner) = servers.get(&key).and_then(Weak::upgrade) {
            return Ok(Self { inner });
        }
        let server = Self::start()?;
        servers.insert(key, Arc::downgrade(&server.inner));
        Ok(server)
    }
    pub fn start() -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}", listener.local_addr()?);
        let shared = Arc::new(Shared {
            token: format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            ),
            windows: Mutex::new(HashMap::new()),
            owners: Mutex::new(HashMap::new()),
        });
        let state = shared.clone();
        let (stop, rx) = oneshot::channel();
        std::thread::Builder::new()
            .name("backchat-browser-mcp".into())
            .spawn(move || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(async move {
                        let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                        let router = Router::new().fallback(handle).with_state(state);
                        let _ = axum::serve(listener, router)
                            .with_graceful_shutdown(async move {
                                let _ = rx.await;
                            })
                            .await;
                    });
            })?;
        Ok(Self {
            inner: Arc::new(Inner {
                shared,
                url,
                stop: Mutex::new(Some(stop)),
            }),
        })
    }
    pub fn descriptor(&self, task: &str) -> Value {
        let encoded = task
            .as_bytes()
            .iter()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(b) {
                    (*b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect::<String>();
        json!({"id":"backchat-browser","type":"http","name":"Backchat Browser","url":format!("{}/mcp/{encoded}",self.inner.url),"headers":[{"name":"Authorization","value":format!("Bearer {}",self.inner.shared.token)}]})
    }
    pub async fn dispatch(&self, task: &str, name: &str, arguments: Value) -> Result<Value> {
        let (tx, rx) = oneshot::channel();
        let owner = self.inner.shared.owners.lock().unwrap().get(task).cloned();
        let sender = {
            let windows = self.inner.shared.windows.lock().unwrap();
            owner
                .as_ref()
                .and_then(|id| windows.get(id))
                .or_else(|| windows.values().next())
                .cloned()
        }
        .context("Browser window is unavailable")?;
        sender
            .send(BrowserRequest {
                task: task.into(),
                name: name.into(),
                arguments,
                reply: tx,
            })
            .map_err(|_| anyhow::anyhow!("Browser window is unavailable"))?;
        tokio::time::timeout(Duration::from_secs(60), rx)
            .await
            .context("Browser UI request timed out")?
            .context("Browser window closed")?
            .map_err(anyhow::Error::msg)
    }
    pub fn subscribe(&self) -> BrowserSubscription {
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = mpsc::channel();
        self.inner
            .shared
            .windows
            .lock()
            .unwrap()
            .insert(id.clone(), tx);
        BrowserSubscription {
            harness: self.clone(),
            id,
            rx,
        }
    }
}
pub fn tools() -> Vec<Value> {
    serde_json::from_str(include_str!("../../../fixtures/browser-harness-tools.json"))
        .expect("original tool definitions")
}
fn json_response(status: u16, value: Value) -> Response {
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Body::from(value.to_string()))
        .unwrap()
}
fn mcp(value: Value) -> Response {
    Response::builder()
        .status(200)
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .body(Body::from(format!("event: message\ndata: {}\n\n", value)))
        .unwrap()
}
fn tool_error(message: String) -> Value {
    json!({"content":[{"type":"text","text":message}],"isError":true})
}
async fn handle(State(state): State<Arc<Shared>>, request: Request) -> Response {
    if request
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        != Some(&format!("Bearer {}", state.token))
    {
        return json_response(401, json!({"error":"Unauthorized"}));
    }
    let path = request.uri().path();
    let Some(task) = path
        .strip_prefix("/mcp/")
        .filter(|p| !p.is_empty() && !p.contains('/'))
    else {
        return json_response(404, json!({"error":"Not found"}));
    };
    let task = percent_decode(task);
    if request.method() != Method::POST {
        return json_response(
            405,
            json!({"jsonrpc":"2.0","error":{"code":-32000,"message":"Method not allowed"},"id":null}),
        );
    }
    let body = match to_bytes(request.into_body(), 16 * 1024 * 1024).await {
        Ok(b) => b,
        Err(e) => {
            return json_response(
                500,
                json!({"jsonrpc":"2.0","error":{"code":-32603,"message":e.to_string()},"id":null}),
            );
        }
    };
    let body: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return json_response(
                500,
                json!({"jsonrpc":"2.0","error":{"code":-32603,"message":e.to_string()},"id":null}),
            );
        }
    };
    let id = body["id"].clone();
    let method = body["method"].as_str().unwrap_or("");
    if id.is_null() && method.starts_with("notifications/") {
        return Response::builder().status(202).body(Body::empty()).unwrap();
    }
    let result = match method {
        "initialize" => {
            json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{"listChanged":true}},"serverInfo":{"name":"backchat-browser","version":"1.0.0"}})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":tools()}),
        "tools/call" => {
            let name = body["params"]["name"].as_str().unwrap_or("").to_string();
            let arguments = body["params"]
                .get("arguments")
                .cloned()
                .unwrap_or(json!({}));
            if let Some(tool) = tools().iter().find(|t| t["name"] == name) {
                match validate_arguments(&arguments, &tool["inputSchema"]) {
                    Err(error) => tool_error(format!(
                        "MCP error -32602: Invalid arguments for tool {name}: {error}"
                    )),
                    Ok(()) => {
                        let (tx, rx) = oneshot::channel();
                        let owner = state.owners.lock().unwrap().get(&task).cloned();
                        let sender = {
                            let windows = state.windows.lock().unwrap();
                            owner
                                .as_ref()
                                .and_then(|id| windows.get(id))
                                .or_else(|| windows.values().next())
                                .cloned()
                        };
                        let request = BrowserRequest {
                            task,
                            name,
                            arguments,
                            reply: tx,
                        };
                        if sender.is_some_and(|s| s.send(request).is_ok()) {
                            match tokio::time::timeout(Duration::from_secs(60), rx).await {
                                Ok(Ok(Ok(value))) => value,
                                Ok(Ok(Err(error))) => tool_error(error),
                                _ => tool_error("Browser UI request timed out".into()),
                            }
                        } else {
                            tool_error("Browser window is unavailable".into())
                        }
                    }
                }
            } else {
                tool_error(format!("MCP error -32602: Tool {name} not found"))
            }
        }
        _ => {
            return mcp(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}),
            );
        }
    };
    mcp(json!({"result":result,"jsonrpc":"2.0","id":id}))
}
fn percent_decode(s: &str) -> String {
    let mut bytes = Vec::new();
    let mut iter = s.as_bytes().iter().copied();
    while let Some(b) = iter.next() {
        if b == b'%' {
            let a = iter.next().unwrap_or(b'0');
            let b = iter.next().unwrap_or(b'0');
            if let Ok(value) = u8::from_str_radix(&String::from_utf8_lossy(&[a, b]), 16) {
                bytes.push(value)
            }
        } else {
            bytes.push(b)
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
fn validate_arguments(value: &Value, schema: &Value) -> Result<()> {
    let object = value.as_object().context("expected object")?;
    for required in schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        anyhow::ensure!(object.contains_key(required), "{required} is required");
    }
    for (key, schema) in schema["properties"].as_object().into_iter().flatten() {
        let Some(v) = object.get(key) else { continue };
        let valid = match schema["type"].as_str() {
            Some("string") => v.is_string(),
            Some("boolean") => v.is_boolean(),
            Some("integer") => v.is_i64() || v.is_u64(),
            Some("number") => v.is_number(),
            _ => true,
        };
        anyhow::ensure!(valid, "{key} has incorrect type");
        if let Some(options) = schema["enum"].as_array() {
            anyhow::ensure!(options.contains(v), "{key} has invalid value");
        }
        if let Some(n) = v.as_f64() {
            if let Some(min) = schema["minimum"].as_f64() {
                anyhow::ensure!(n >= min, "{key} is below minimum");
            }
            if let Some(max) = schema["maximum"].as_f64() {
                anyhow::ensure!(n <= max, "{key} exceeds maximum");
            }
        }
    }
    Ok(())
}
