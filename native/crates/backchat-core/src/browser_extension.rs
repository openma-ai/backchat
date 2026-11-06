//! Original Chrome extension localhost transport: registration, long polls and
//! command-result ownership. The extension package remains the browser API shim.
use anyhow::{Context, Result, bail};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{Method, StatusCode},
    response::Response,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    net::TcpListener,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};
use tokio::sync::{Notify, oneshot};

struct Data {
    registration: Option<Value>,
    health: Value,
    queue: VecDeque<Value>,
    pending: HashMap<String, oneshot::Sender<std::result::Result<Value, String>>>,
}
struct Shared {
    data: Mutex<Data>,
    changed: Notify,
    long_poll: Duration,
    command_timeout: Duration,
}
struct Inner {
    shared: Arc<Shared>,
    stop: Mutex<Option<oneshot::Sender<()>>>,
    url: String,
}
impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.get_mut().unwrap().take() {
            let _ = stop.send(());
        }
        self.shared.changed.notify_waiters();
    }
}
#[derive(Clone)]
pub struct ExtensionBridge {
    inner: Arc<Inner>,
}
impl ExtensionBridge {
    pub fn shared() -> Result<Self> {
        static SHARED: OnceLock<Mutex<Weak<Inner>>> = OnceLock::new();
        let mut cached = SHARED
            .get_or_init(|| Mutex::new(Weak::new()))
            .lock()
            .unwrap();
        if let Some(inner) = cached.upgrade() {
            return Ok(Self { inner });
        }
        let port = std::env::var("BACKCHAT_BROWSER_EXTENSION_PORT")
            .ok()
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(29174);
        let bridge = Self::bind(port)?;
        *cached = Arc::downgrade(&bridge.inner);
        Ok(bridge)
    }
    pub fn bind(port: u16) -> Result<Self> {
        Self::bind_with_timeouts(port, Duration::from_secs(30), Duration::from_secs(25))
    }
    pub fn bind_with_timeouts(
        port: u16,
        command_timeout: Duration,
        long_poll: Duration,
    ) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}", listener.local_addr()?);
        let shared = Arc::new(Shared {
            data: Mutex::new(Data {
                registration: None,
                health: json!({"status":"disconnected"}),
                queue: VecDeque::new(),
                pending: HashMap::new(),
            }),
            changed: Notify::new(),
            long_poll,
            command_timeout,
        });
        let state = shared.clone();
        let (stop, rx) = oneshot::channel();
        std::thread::Builder::new()
            .name("backchat-browser-extension".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("browser bridge runtime");
                runtime.block_on(async move {
                    let listener = tokio::net::TcpListener::from_std(listener)
                        .expect("browser bridge listener");
                    let router = Router::new().fallback(handle).with_state(state.clone());
                    let _ = axum::serve(listener, router)
                        .with_graceful_shutdown(async move {
                            let _ = rx.await;
                            state.changed.notify_waiters();
                        })
                        .await;
                });
            })?;
        Ok(Self {
            inner: Arc::new(Inner {
                shared,
                stop: Mutex::new(Some(stop)),
                url,
            }),
        })
    }
    pub fn url(&self) -> &str {
        &self.inner.url
    }
    pub fn registration(&self) -> Option<Value> {
        self.inner.shared.data.lock().unwrap().registration.clone()
    }
    pub fn health(&self) -> Value {
        let state = self.inner.shared.data.lock().unwrap();
        let mut h = state.health.clone();
        h["pendingCommandCount"] = json!(state.pending.len());
        h["queuedCommandCount"] = json!(state.queue.len());
        h
    }
    pub async fn send_command(&self, command: Value) -> Result<Value> {
        let id = command["id"]
            .as_str()
            .context("command id is required")?
            .to_owned();
        let kind = command["type"]
            .as_str()
            .context("command type is required")?
            .to_owned();
        let (tx, rx) = oneshot::channel();
        {
            let mut state = self.inner.shared.data.lock().unwrap();
            if state.registration.is_none() {
                state.health["status"] = json!("disconnected");
                state.health["lastError"] = json!("Chrome extension bridge is not connected");
                bail!("Chrome extension bridge is not connected")
            }
            state.health["status"] = json!("connected");
            state.health["lastCommandAt"] = json!(now());
            state.health["lastCommandType"] = json!(kind);
            state.queue.push_back(command);
            state.pending.insert(id.clone(), tx);
        }
        self.inner.shared.changed.notify_waiters();
        match tokio::time::timeout(self.inner.shared.command_timeout, rx).await {
            Ok(Ok(Ok(value))) => Ok(value),
            Ok(Ok(Err(error))) => bail!(error),
            Ok(Err(_)) => bail!("Chrome extension bridge closed"),
            Err(_) => {
                let mut state = self.inner.shared.data.lock().unwrap();
                state.pending.remove(&id);
                state.queue.retain(|v| v["id"] != id);
                let error = format!("Chrome extension command timed out: {kind}");
                state.health["status"] = json!("command-timeout");
                state.health["lastError"] = json!(error);
                bail!(error)
            }
        }
    }
}
fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
fn response(status: u16, body: impl Into<Body>, json: bool) -> Response {
    Response::builder()
        .status(StatusCode::from_u16(status).unwrap())
        .header("access-control-allow-headers", "content-type")
        .header("access-control-allow-methods", "GET, POST, OPTIONS")
        .header("access-control-allow-origin", "*")
        .header("access-control-allow-private-network", "true")
        .header(
            "content-type",
            if json {
                "application/json; charset=utf-8"
            } else {
                "text/plain; charset=utf-8"
            },
        )
        .body(body.into())
        .unwrap()
}
fn reply(value: Value) -> Response {
    response(200, value.to_string(), true)
}
fn required<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("{k} is required"))
}
async fn payload(request: Request, label: &str) -> Result<Value> {
    let bytes = tokio::time::timeout(
        Duration::from_secs(5),
        to_bytes(request.into_body(), usize::MAX),
    )
    .await
    .context("request body timed out")??;
    let v: Value = serde_json::from_slice(&bytes)?;
    if !v.is_object() {
        bail!("{label} must be an object")
    };
    Ok(v)
}
async fn handle(State(state): State<Arc<Shared>>, request: Request) -> Response {
    match handle_inner(state, request).await {
        Ok(r) => r,
        Err(e) => response(400, e.to_string(), false),
    }
}
async fn handle_inner(state: Arc<Shared>, request: Request) -> Result<Response> {
    let method = request.method().clone();
    let url = url::Url::parse(&format!("http://127.0.0.1{}", request.uri()))?;
    if method == Method::OPTIONS {
        return Ok(response(204, "", false));
    }
    if method == Method::POST && url.path() == "/register" {
        let input = payload(request, "registration payload").await?;
        let mut registration = json!({});
        for key in ["extensionId", "extensionVersion", "instanceId"] {
            registration[key] = json!(required(&input, key)?)
        }
        if input["profileName"].is_string() {
            registration["profileName"] = input["profileName"].clone()
        }
        let mut data = state.data.lock().unwrap();
        data.registration = Some(registration);
        data.health["status"] = json!("connected");
        data.health["lastConnectedAt"] = json!(now());
        data.health.as_object_mut().unwrap().remove("lastError");
        return Ok(reply(json!({"ok":true})));
    }
    if method == Method::GET && url.path() == "/commands/next" {
        let instance = url
            .query_pairs()
            .find(|(k, _)| k == "instanceId")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default();
        let deadline = tokio::time::Instant::now() + state.long_poll;
        loop {
            let notified = state.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut data = state.data.lock().unwrap();
                if !data
                    .registration
                    .as_ref()
                    .is_some_and(|v| v["instanceId"] == instance)
                {
                    return Ok(response(404, "extension is not registered", false));
                }
                if let Some(command) = data.queue.pop_front() {
                    return Ok(reply(command));
                }
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return Ok(response(204, "", false));
            }
        }
    }
    if method == Method::POST && url.path() == "/commands/result" {
        let input = payload(request, "command result").await?;
        let instance = required(&input, "instanceId")?;
        let id = required(&input, "id")?;
        let mut data = state.data.lock().unwrap();
        if !data
            .registration
            .as_ref()
            .is_some_and(|v| v["instanceId"] == instance)
        {
            return Ok(response(404, "extension is not registered", false));
        }
        let Some(tx) = data.pending.remove(id) else {
            return Ok(response(404, "command is not pending", false));
        };
        if input["ok"] == true {
            data.health["status"] = json!("connected");
            data.health.as_object_mut().unwrap().remove("lastError");
            let _ = tx.send(Ok(input["result"].clone()));
        } else {
            let error = input["error"]
                .as_str()
                .unwrap_or("Chrome extension command failed")
                .to_owned();
            data.health["status"] = json!("command-error");
            data.health["lastError"] = json!(error);
            let _ = tx.send(Err(error));
        }
        return Ok(reply(json!({"ok":true})));
    }
    Ok(response(404, "not found", false))
}
