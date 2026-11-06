//! Original browser-plugin service and its independent HTTP MCP transport.
pub mod contract;
mod native;
use crate::{browser_extension::ExtensionBridge, browser_harness::BrowserHarness};
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::Method,
    response::Response,
};
pub use native::native_operation;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
struct Service {
    root: PathBuf,
    harness: BrowserHarness,
    bridge: Option<ExtensionBridge>,
    selected: Mutex<HashMap<String, String>>,
    names: Mutex<HashMap<String, String>>,
    aliases: Mutex<Vec<(String, String)>>,
    sequence: AtomicU64,
    viewport: Mutex<Value>,
}
struct Inner {
    service: Arc<Service>,
    url: String,
    token: String,
    stop: Mutex<Option<oneshot::Sender<()>>>,
}
impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(tx) = self.stop.get_mut().unwrap().take() {
            let _ = tx.send(());
        }
    }
}
#[derive(Clone)]
pub struct BrowserPlugin {
    inner: Arc<Inner>,
}
impl BrowserPlugin {
    pub fn shared(root: &Path) -> Result<Self> {
        static INSTANCES: OnceLock<Mutex<HashMap<PathBuf, Weak<Inner>>>> = OnceLock::new();
        std::fs::create_dir_all(root)?;
        let root = root.canonicalize()?;
        let mut instances = INSTANCES
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap();
        if let Some(inner) = instances.get(&root).and_then(Weak::upgrade) {
            return Ok(Self { inner });
        }
        let harness = BrowserHarness::shared(&root)?;
        let service = Arc::new(Service {
            root: root.clone(),
            harness,
            bridge: ExtensionBridge::shared().ok(),
            selected: Mutex::default(),
            names: Mutex::default(),
            aliases: Mutex::default(),
            sequence: AtomicU64::new(0),
            viewport: Mutex::new(json!({"width":1280,"height":720})),
        });
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}/mcp", listener.local_addr()?);
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let state = HttpState {
            service: service.clone(),
            token: token.clone(),
        };
        let (tx, rx) = oneshot::channel();
        std::thread::Builder::new()
            .name("backchat-browser-plugin".into())
            .spawn(move || {
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(async move {
                        let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                        let _ =
                            axum::serve(listener, Router::new().fallback(http).with_state(state))
                                .with_graceful_shutdown(async move {
                                    let _ = rx.await;
                                })
                                .await;
                    });
            })?;
        let inner = Arc::new(Inner {
            service,
            url,
            token,
            stop: Mutex::new(Some(tx)),
        });
        instances.insert(root, Arc::downgrade(&inner));
        Ok(Self { inner })
    }
    pub fn descriptor(&self) -> Value {
        json!({"id":"backchat-browser-plugin","type":"http","name":"backchat-browser","url":self.inner.url,"headers":[{"name":"Authorization","value":format!("Bearer {}",self.inner.token)}]})
    }
    pub async fn call(&self, name: &str, args: Value) -> Value {
        self.inner.service.call(name, args).await
    }
}
impl Service {
    async fn call(&self, name: &str, args: Value) -> Value {
        match contract::decode(name, &args) {
            Ok(call) => match self.execute(&call).await {
                Ok(value) => contract::output(&call, value),
                Err(e) => contract::error_result(e),
            },
            Err(e) => contract::error_result(e),
        }
    }
    fn canonical(&self, name: &str) -> Result<&'static str> {
        match name {
            "iab" | "backchat-iab" => Ok("backchat-iab"),
            "chrome" | "extension" | "chrome-extension" => Ok("chrome-extension"),
            _ => bail!("Browser is not available: {name}"),
        }
    }
    fn descriptor(&self, id: &str) -> Value {
        let rows: Vec<Value> = serde_json::from_str(include_str!(
            "../../../fixtures/browser-plugin-descriptors.json"
        ))
        .unwrap();
        let mut row = rows[if id == "backchat-iab" { 0 } else { 1 }].clone();
        if id == "chrome-extension" {
            let health = self
                .bridge
                .as_ref()
                .map(|b| b.health())
                .unwrap_or(json!({"status":"starting"}));
            let port = self
                .bridge
                .as_ref()
                .and_then(|b| url::Url::parse(b.url()).ok())
                .and_then(|u| u.port())
                .unwrap_or(29174);
            let mut metadata =
                json!({"bridgePort":port.to_string(),"bridgeStatus":health["status"]});
            for (from, to) in [
                ("pendingCommandCount", "bridgePendingCommands"),
                ("queuedCommandCount", "bridgeQueuedCommands"),
                ("lastConnectedAt", "bridgeLastConnectedAt"),
                ("lastCommandAt", "bridgeLastCommandAt"),
                ("lastCommandType", "bridgeLastCommandType"),
                ("lastError", "bridgeLastError"),
            ] {
                if let Some(v) = health.get(from) {
                    metadata[to] = json!(v.as_str().map(str::to_owned).unwrap_or(v.to_string()));
                }
            }
            if let Some(registration) = self.bridge.as_ref().and_then(|b| b.registration()) {
                for (k, v) in registration.as_object().into_iter().flatten() {
                    metadata[k] = v.clone();
                }
            }
            row["metadata"] = metadata;
        }
        if let Some(name) = self.names.lock().unwrap().get(id) {
            row["metadata"]["sessionName"] = json!(name);
        }
        row
    }
    async fn backend(&self, id: &str, method: &str, params: Value) -> Result<Value> {
        if id == "backchat-iab" {
            let mut params = params;
            if let Some(tab) = params["tabId"].as_str() {
                let aliases = self.aliases.lock().unwrap();
                let actual = aliases
                    .iter()
                    .find(|(alias, _)| alias == tab)
                    .map(|(_, actual)| actual.clone())
                    .with_context(|| format!("tabs.get could not find tab id \"{tab}\""))?;
                params["tabId"] = json!(actual);
            }
            let mut result = self
                .harness
                .dispatch("__browser_plugin", &format!("plugin.{method}"), params)
                .await?;
            if method == "create" {
                let actual = result["id"]
                    .as_str()
                    .context("Browser create returned no id")?
                    .to_owned();
                let id = {
                    let mut aliases = self.aliases.lock().unwrap();
                    let id = (aliases.len() + 1).to_string();
                    aliases.push((id.clone(), actual));
                    id
                };
                result["id"] = json!(id);
            } else if method == "list" {
                for row in result.as_array_mut().into_iter().flatten() {
                    self.alias_row(row);
                }
            } else if matches!(method, "get" | "goto" | "reload" | "back" | "forward") {
                self.alias_row(&mut result);
            }
            return Ok(result);
        }
        let bridge = self
            .bridge
            .as_ref()
            .context("Chrome extension bridge is not available")?;
        let command = match method {
            "list" => "tabs.list",
            "userTabs" => "tabs.userOpenTabs",
            "create" => "tabs.create",
            "get" => {
                let list=bridge.send_command(json!({"id":format!("chrome-{}",self.sequence.fetch_add(1,Ordering::Relaxed)+1),"type":"tabs.list"})).await?;
                return list
                    .as_array()
                    .context("Chrome extension returned invalid tabs list")?
                    .iter()
                    .find(|r| r["id"] == params["tabId"])
                    .cloned()
                    .with_context(|| {
                        format!("tabs.get could not find tab id {}", params["tabId"])
                    });
            }
            "cuaClick" => "tab.coordinateClick",
            "press" => "tab.keypress",
            "getDialog" => "tab.dialog",
            "acceptDialog" => "tab.dialogAccept",
            "dismissDialog" => "tab.dialogDismiss",
            _ => "",
        };
        let kind = if command.is_empty() {
            format!("tab.{method}")
        } else {
            command.to_owned()
        };
        let mut command = params;
        command["id"] = json!(format!(
            "chrome-{}",
            self.sequence.fetch_add(1, Ordering::Relaxed) + 1
        ));
        command["type"] = json!(kind);
        let value = bridge.send_command(command).await?;
        match method {
            "list" | "userTabs" => Ok(json!(
                value
                    .as_array()
                    .context("Chrome extension returned invalid tabs list")?
                    .iter()
                    .map(read_extension_tab)
                    .collect::<Result<Vec<_>>>()?
            )),
            "get" | "goto" | "create" | "reload" | "back" | "forward" => read_extension_tab(&value),
            "screenshot" => {
                use base64::Engine;
                let s = value
                    .as_str()
                    .context("Chrome extension returned invalid screenshot")?;
                let (mime, data) = if s.starts_with("data:") {
                    (
                        s[5..].split(';').next().unwrap_or(""),
                        s.split_once(',').map(|x| x.1).unwrap_or(s),
                    )
                } else {
                    ("", s)
                };
                let bytes = base64::engine::general_purpose::STANDARD.decode(data)?;
                Ok(json!({"base64":data,"mimeType":if mime.is_empty(){sniff(&bytes)}else{mime}}))
            }
            _ => Ok(value),
        }
    }
    fn alias_row(&self, row: &mut Value) {
        if let Some(actual) = row["id"].as_str() {
            if let Some((alias, _)) = self
                .aliases
                .lock()
                .unwrap()
                .iter()
                .find(|(_, a)| a == actual)
            {
                row["id"] = json!(alias);
            }
        }
    }
    async fn tabs(&self, id: &str) -> Result<Vec<Value>> {
        Ok(self
            .backend(id, "list", json!({}))
            .await?
            .as_array()
            .context("Browser returned invalid tabs")?
            .clone())
    }
    async fn checked_tab(&self, id: &str, tab: &str) -> Result<Value> {
        let tabs = self.tabs(id).await?;
        ensure!(
            tabs.iter().any(|t| t["id"] == tab),
            "tabs.get could not find tab id \"{tab}\"; open tabs: {}",
            if tabs.is_empty() {
                "none".into()
            } else {
                tabs.iter()
                    .filter_map(|t| t["id"].as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
        self.backend(id, "get", json!({"tabId":tab})).await
    }
    async fn execute(&self, call: &contract::Call) -> Result<Value> {
        let m = call.method;
        let arg = call.args.first().cloned().unwrap_or(json!({}));
        if m == "documentation" {
            return Ok(json!(include_str!("../assets/browser/documentation.txt")));
        }
        if m == "listBrowsers" {
            return Ok(json!([
                self.descriptor("backchat-iab"),
                self.descriptor("chrome-extension")
            ]));
        }
        if matches!(m, "clipboardReadText" | "clipboardWriteText") {
            return self
                .harness
                .dispatch(
                    "__browser_plugin",
                    &format!("plugin.{m}"),
                    json!({"text":arg}),
                )
                .await;
        }
        if m == "goto" {
            let policy = default_url_policy(arg["url"].as_str().unwrap());
            ensure!(
                policy["allowed"] == true,
                "Browser URL blocked: {}",
                policy["reason"]
                    .as_str()
                    .unwrap_or("blocked by browser URL policy")
            );
        }
        let browser = arg.as_str().or(arg["browser"].as_str()).unwrap_or("");
        let id = self.canonical(browser)?;
        let mut params = if arg.is_object() {
            arg.clone()
        } else {
            json!({})
        };
        params.as_object_mut().unwrap().remove("browser");
        let tab = arg["tabId"].as_str().unwrap_or("");
        match m {
            "getBrowser" => Ok(self.descriptor(id)),
            "listTabs" => Ok(json!(self.tabs(id).await?)),
            "userOpenTabs" => {
                if id == "backchat-iab" {
                    Ok(json!([]))
                } else {
                    self.backend(id, "userTabs", json!({})).await
                }
            }
            "getTab" | "selectTab" => {
                let row = self.checked_tab(id, tab).await?;
                if m == "selectTab" {
                    self.selected.lock().unwrap().insert(id.into(), tab.into());
                    if id == "backchat-iab" {
                        self.backend(id, "select", params).await?;
                    }
                }
                Ok(row)
            }
            "selectedTab" => {
                let selected = self.selected.lock().unwrap().get(id).cloned();
                if let Some(selected) = selected {
                    Ok(self
                        .tabs(id)
                        .await?
                        .into_iter()
                        .find(|t| t["id"] == selected)
                        .unwrap_or(Value::Null))
                } else {
                    Ok(Value::Null)
                }
            }
            "nameSession" => {
                let name = arg["name"].as_str().unwrap().trim();
                ensure!(!name.is_empty(), "Browser session name cannot be empty");
                self.names.lock().unwrap().insert(id.into(), name.into());
                Ok(json!({"browser":id,"name":name}))
            }
            "getSessionName" => Ok(self
                .names
                .lock()
                .unwrap()
                .get(id)
                .map(|s| json!(s))
                .unwrap_or(Value::Null)),
            "newTab" => {
                let viewport = self.viewport.lock().unwrap().clone();
                let row = self.backend(id, "create", viewport).await?;
                if let Some(tab) = row["id"].as_str() {
                    self.selected.lock().unwrap().insert(id.into(), tab.into());
                }
                Ok(row)
            }
            "goto" | "reload" | "back" | "forward" => {
                let row = self.backend(id, m, params).await?;
                self.selected.lock().unwrap().insert(id.into(), tab.into());
                Ok(row)
            }
            "closeTab" => {
                self.backend(id, "close", params).await?;
                let mut selected = self.selected.lock().unwrap();
                if selected.get(id).is_some_and(|s| s == tab) {
                    selected.remove(id);
                }
                Ok(Value::Null)
            }
            "title" | "url" => {
                let row = self.backend(id, "get", params).await?;
                Ok(row[m].clone())
            }
            "getVisibility" | "setVisibility" | "setViewport" | "resetViewport" => {
                ensure!(
                    id == "backchat-iab",
                    "Browser {id} does not support {}",
                    if m.ends_with("Visibility") {
                        "visibility"
                    } else {
                        "viewport"
                    }
                );
                if m == "setVisibility" {
                    params["visible"] = call.args[1].clone();
                }
                if matches!(m, "setViewport" | "resetViewport") {
                    params = if m == "resetViewport" {
                        json!({"width":1280,"height":720})
                    } else {
                        call.args[1].clone()
                    };
                    *self.viewport.lock().unwrap() = params.clone();
                }
                self.backend(id, m, params).await
            }
            "waitForURL" | "waitForLoadState" => {
                let timeout = wait_ms(arg.get("timeoutMs"), 30000, "timeoutMs", m)?;
                let poll = wait_ms(arg.get("pollMs"), 50, "pollMs", m)?;
                let state = arg[if m == "waitForURL" {
                    "waitUntil"
                } else {
                    "state"
                }]
                .as_str()
                .unwrap_or("load");
                let end = Instant::now() + Duration::from_millis(timeout);
                loop {
                    let row = self.backend(id, "get", json!({"tabId":tab})).await?;
                    let url_ok = m != "waitForURL" || row["url"] == arg["url"];
                    let needs_state = m == "waitForLoadState" || arg.get("waitUntil").is_some();
                    let ready = if url_ok && needs_state {
                        self.backend(
                            id,
                            "evaluate",
                            json!({"tabId":tab,"expression":"document.readyState"}),
                        )
                        .await?
                        .as_str()
                        .unwrap_or("")
                        .to_owned()
                    } else {
                        String::new()
                    };
                    if url_ok
                        && (!needs_state
                            || ready == "complete"
                            || state == "domcontentloaded" && ready == "interactive")
                    {
                        self.selected.lock().unwrap().insert(id.into(), tab.into());
                        return Ok(row);
                    }
                    if Instant::now() >= end {
                        if !url_ok {
                            bail!(
                                "Timed out waiting for tab {tab} to reach URL {}; last URL: {}",
                                arg["url"].as_str().unwrap_or(""),
                                row["url"].as_str().unwrap_or("unknown")
                            )
                        }
                        bail!(
                            "Timed out waiting for tab {tab} to reach load state {state}; last readyState: {}",
                            if ready.is_empty() { "unknown" } else { &ready }
                        )
                    }
                    tokio::time::sleep(
                        Duration::from_millis(poll)
                            .min(end.saturating_duration_since(Instant::now())),
                    )
                    .await;
                }
            }
            "devLogs" => {
                let value = self.backend(id, "devLogs", params).await?;
                Ok(json!(filter_logs(
                    value
                        .as_array()
                        .context("Browser returned invalid dev logs")?,
                    &arg
                )))
            }
            "bundleAssets" => {
                let assets = self.backend(id, "pageAssets", params).await?;
                bundle_assets(&self.root, browser, tab, assets).await
            }
            "click" | "cuaClick" | "domCuaClick" | "locatorClick" => {
                let dialog = self.backend(id, "getDialog", json!({"tabId":tab})).await?;
                ensure!(
                    dialog.is_null(),
                    "Cannot click while a JavaScript dialog is active"
                );
                self.backend(id, m, params).await
            }
            _ => self.backend(id, m, params).await,
        }
    }
}
fn read_extension_tab(v: &Value) -> Result<Value> {
    ensure!(v.is_object(), "Chrome extension returned invalid tab");
    ensure!(v["id"].is_string(), "Chrome extension tab requires id");
    let mut row = json!({"id":v["id"]});
    for k in ["title", "url"] {
        if v[k].is_string() {
            row[k] = v[k].clone();
        }
    }
    Ok(row)
}
pub fn default_url_policy(raw: &str) -> Value {
    match url::Url::parse(raw) {
        Ok(url)
            if matches!(url.scheme(), "http" | "https")
                || url.scheme() == "about" && url.path() == "blank" =>
        {
            json!({"allowed":true})
        }
        Ok(url) => json!({"allowed":false,"reason":format!("blocked protocol: {}:",url.scheme())}),
        Err(_) => json!({"allowed":false,"reason":"invalid URL"}),
    }
}
fn wait_ms(v: Option<&Value>, fallback: u64, name: &str, op: &str) -> Result<u64> {
    if let Some(v) = v {
        let n = v.as_f64().context("wait requires number")?;
        ensure!(n >= 0., "{op} requires finite {name}");
        Ok(n.floor().max(1.) as u64)
    } else {
        Ok(fallback)
    }
}
fn filter_logs(logs: &[Value], p: &Value) -> Vec<Value> {
    let mut rows: Vec<_> = logs
        .iter()
        .filter(|r| {
            let page = p["pageUrl"].as_str().unwrap_or("");
            let needle = p["filter"].as_str().unwrap_or("").to_lowercase();
            (page.is_empty() || r["url"] == page)
                && p["levels"]
                    .as_array()
                    .is_none_or(|levels| levels.is_empty() || levels.contains(&r["level"]))
                && (needle.is_empty()
                    || r["message"]
                        .as_str()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&needle)
                    || r["url"]
                        .as_str()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&needle))
        })
        .cloned()
        .collect();
    if let Some(limit) = p["limit"].as_u64() {
        rows.drain(..rows.len().saturating_sub(limit as usize));
    }
    rows
}
fn sniff(b: &[u8]) -> &'static str {
    if b.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else {
        "application/octet-stream"
    }
}
async fn bundle_assets(root: &Path, browser: &str, tab: &str, assets: Value) -> Result<Value> {
    let dir = root
        .join("browser-assets")
        .join(uuid::Uuid::new_v4().to_string());
    tokio::fs::create_dir_all(&dir).await?;
    let client = reqwest::Client::new();
    let mut rows = vec![];
    for (index, asset) in assets
        .as_array()
        .context("Invalid browser assets")?
        .iter()
        .enumerate()
    {
        let mut row = asset.clone();
        let result = async {
            let url = url::Url::parse(asset["url"].as_str().unwrap_or(""));
            let url = match url {
                Ok(u) => u,
                Err(_) => {
                    row["status"] = json!("skipped");
                    row["reason"] = json!("invalid URL");
                    return Ok::<_, anyhow::Error>(());
                }
            };
            if !matches!(url.scheme(), "http" | "https") {
                row["status"] = json!("skipped");
                row["reason"] = json!(format!("unsupported protocol: {}:", url.scheme()));
                return Ok(());
            }
            let response = client.get(url.clone()).send().await?;
            ensure!(
                response.status().is_success(),
                "HTTP {} {}",
                response.status().as_u16(),
                response.status().canonical_reason().unwrap_or("")
            );
            let mime = response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let bytes = response.bytes().await?;
            let decoded = percent_decode(url.path());
            let raw = decoded.rsplit('/').next().unwrap_or("asset");
            let safe = regex::Regex::new(r"[^a-zA-Z0-9._-]+")
                .unwrap()
                .replace_all(raw, "-");
            let safe = safe.trim_matches('-');
            let path = dir.join(format!(
                "{:03}-{}",
                index + 1,
                if safe.is_empty() { "asset" } else { safe }
            ));
            tokio::fs::write(&path, &bytes).await?;
            row["status"] = json!("saved");
            row["path"] = json!(path);
            row["byteSize"] = json!(bytes.len());
            if let Some(mime) = mime {
                row["mimeType"] = json!(mime)
            }
            Ok(())
        }
        .await;
        if let Err(e) = result {
            row["status"] = json!("failed");
            row["reason"] = json!(e.to_string());
        }
        rows.push(row);
    }
    let manifest = dir.join("manifest.json");
    tokio::fs::write(
        &manifest,
        serde_json::to_vec_pretty(&json!({"browser":browser,"tabId":tab,"assets":rows}))?,
    )
    .await?;
    Ok(json!({"directory":dir,"manifestPath":manifest,"assets":rows}))
}
fn percent_decode(s: &str) -> String {
    let mut bytes = vec![];
    let mut it = s.bytes();
    while let Some(b) = it.next() {
        if b == b'%' {
            let a = it.next().unwrap_or(b'0');
            let b = it.next().unwrap_or(b'0');
            if let Ok(v) = u8::from_str_radix(&String::from_utf8_lossy(&[a, b]), 16) {
                bytes.push(v)
            }
        } else {
            bytes.push(b)
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
#[derive(Clone)]
struct HttpState {
    service: Arc<Service>,
    token: String,
}
fn response(status: u16, value: Value) -> Response {
    Response::builder()
        .status(status)
        .header("content-type", "application/json; charset=utf-8")
        .body(Body::from(value.to_string()))
        .unwrap()
}
fn text_response(status: u16, s: &str) -> Response {
    Response::builder()
        .status(status)
        .header("content-type", "text/plain; charset=utf-8")
        .body(Body::from(s.to_owned()))
        .unwrap()
}
fn rpc_error(id: Value, code: i32, message: impl ToString) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message.to_string()}})
}
async fn http(State(state): State<HttpState>, request: Request) -> Response {
    if request.method() != Method::POST {
        return text_response(405, "method not allowed");
    }
    if request
        .headers()
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        != Some(&format!("Bearer {}", state.token))
    {
        return text_response(401, "unauthorized");
    }
    let body = match to_bytes(request.into_body(), 16 * 1024 * 1024)
        .await
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    {
        Some(body) => body,
        None => return response(400, rpc_error(Value::Null, -32700, "parse error")),
    };
    if let Some(batch) = body.as_array() {
        let rows = futures_util::future::join_all(
            batch
                .iter()
                .filter(|v| has_id(v))
                .map(|item| message(&state.service, item)),
        )
        .await;
        response(200, json!(rows))
    } else if !has_id(&body) {
        text_response(202, "")
    } else {
        response(200, message(&state.service, &body).await)
    }
}
fn has_id(v: &Value) -> bool {
    v.is_object()
        && (v["id"].is_string() || v["id"].is_number() || v.get("id").is_some_and(Value::is_null))
}
async fn message(service: &Service, request: &Value) -> Value {
    let id = request["id"].clone();
    let result = match request["method"].as_str().unwrap_or("") {
        "initialize" => {
            json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"backchat-browser","version":"1.0.0"}})
        }
        "tools/list" => json!({"tools":contract::tools()}),
        "tools/call" => {
            let Some(name) = request["params"]["name"].as_str().filter(|s| !s.is_empty()) else {
                return rpc_error(id, -32602, "tools/call requires name");
            };
            service
                .call(
                    name,
                    request["params"]
                        .get("arguments")
                        .cloned()
                        .unwrap_or(json!({})),
                )
                .await
        }
        _ => {
            return rpc_error(
                id,
                -32601,
                format!(
                    "method not found: {}",
                    request["method"].as_str().unwrap_or("")
                ),
            );
        }
    };
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_url_policy() {
        let rows: Vec<Value> =
            serde_json::from_str(include_str!("../../../fixtures/browser-plugin-policy.json"))
                .unwrap();
        for row in rows {
            assert_eq!(
                default_url_policy(row["url"].as_str().unwrap()),
                row["result"],
                "{}",
                row["url"]
            );
        }
    }
}
