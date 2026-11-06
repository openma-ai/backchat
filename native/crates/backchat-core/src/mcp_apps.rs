//! MCP Apps companion connections and sandbox documents, ported from mcp-app-runtime.ts.
use crate::openma_cloud::{SseDecoder, SseFrame};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{
    Client, Response,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout},
    sync::Mutex as AsyncMutex,
};
pub const MIME: &str = "text/html;profile=mcp-app";
pub const METHODS: &[&str] = &[
    "ping",
    "tools/list",
    "tools/call",
    "resources/list",
    "resources/templates/list",
    "resources/read",
    "prompts/list",
    "prompts/get",
];
pub fn capabilities() -> Value {
    json!({"extensions":{"io.modelcontextprotocol/ui":{"mimeTypes":[MIME]}}})
}
pub fn resource_uri(tool: &Value) -> Option<&str> {
    tool.pointer("/_meta/ui/resourceUri")
        .or_else(|| tool.pointer("/_meta/ui~1resourceUri"))
        .and_then(Value::as_str)
        .filter(|s| s.starts_with("ui://"))
}
pub fn find_tool(name: Option<&str>, tools: &[Value], resource: Option<&str>) -> Option<Value> {
    let candidates: Vec<_> = tools
        .iter()
        .filter_map(|t| {
            let uri = resource_uri(t)?;
            if resource.is_some_and(|r| r != uri) {
                return None;
            }
            if let Some(name) = name.filter(|n| !n.is_empty()) {
                let needle = name.trim().to_lowercase();
                let tool = t["name"].as_str()?.to_lowercase();
                let title = t["title"].as_str().map(str::to_lowercase);
                if needle != tool
                    && title.as_deref() != Some(&needle)
                    && !needle.ends_with(&format!("__{tool}"))
                {
                    return None;
                }
            }
            let mut t = t.clone();
            t["resourceUri"] = json!(uri);
            Some(t)
        })
        .collect();
    (candidates.len() == 1).then(|| candidates[0].clone())
}
pub fn document(html: &str, csp: Option<&Value>) -> String {
    let origins = |field: &str| {
        let mut result = vec![];
        for v in csp.and_then(|v| v[field].as_array()).into_iter().flatten() {
            if let Some(url) = v
                .as_str()
                .and_then(|s| url::Url::parse(s).ok())
                .filter(|u| matches!(u.scheme(), "http" | "https"))
            {
                let origin = url.origin().ascii_serialization();
                if !result.contains(&origin) {
                    result.push(origin)
                }
            }
        }
        result.join(" ")
    };
    let connect = origins("connectDomains");
    let resources = origins("resourceDomains");
    let frames = origins("frameDomains");
    let bases = origins("baseUriDomains");
    let ext = |s: &str| {
        if s.is_empty() {
            String::new()
        } else {
            format!(" {s}")
        }
    };
    let restricted = |s: &str| {
        if s.is_empty() {
            " 'none'".into()
        } else {
            format!(" {s}")
        }
    };
    let policy = [
        "default-src 'none'".into(),
        format!(
            "script-src 'unsafe-inline' 'unsafe-eval' blob:{}",
            ext(&resources)
        ),
        format!("style-src 'unsafe-inline'{}", ext(&resources)),
        format!("img-src data: blob:{}", ext(&resources)),
        format!("font-src data:{}", ext(&resources)),
        format!("media-src data: blob:{}", ext(&resources)),
        format!("connect-src{}", restricted(&connect)),
        format!("frame-src{}", restricted(&frames)),
        format!("base-uri{}", restricted(&bases)),
        "form-action 'none'".into(),
    ]
    .join("; ");
    let meta = format!(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"{}\">",
        policy.replace('&', "&amp;").replace('"', "&quot;")
    );
    let regex = regex::Regex::new(r"(?i)<head(?:\s[^>]*)?>").unwrap();
    if let Some(head) = regex.find(html) {
        let mut out = String::with_capacity(html.len() + meta.len());
        out.push_str(&html[..head.end()]);
        out.push_str(&meta);
        out.push_str(&html[head.end()..]);
        out
    } else {
        format!("<!doctype html><html><head>{meta}</head><body>{html}</body></html>")
    }
}
#[derive(Default)]
pub struct Documents {
    entries: Mutex<VecDeque<(String, String)>>,
}
impl Documents {
    pub fn register(&self, body: String) -> Result<String> {
        ensure!(
            body.len() <= 4 * 1024 * 1024,
            "Sandbox documents must be 4 MB or smaller"
        );
        let token = uuid::Uuid::new_v4().to_string();
        let mut entries = self.entries.lock().unwrap();
        entries.push_back((token.clone(), body));
        while entries.len() > 128 {
            entries.pop_front();
        }
        Ok(format!("oma-mcp-app://view/{token}"))
    }
    pub fn register_app(&self, html: &str, csp: Option<&Value>) -> Result<String> {
        self.register(document(html, csp))
    }
    pub fn resolve(&self, url: &str) -> Option<String> {
        let url = url::Url::parse(url).ok()?;
        if url.scheme() != "oma-mcp-app" || url.host_str() != Some("view") {
            return None;
        }
        self.token(url.path().strip_prefix('/')?)
    }
    pub fn token(&self, token: &str) -> Option<String> {
        if token.contains('/') || token.is_empty() {
            return None;
        }
        self.entries
            .lock()
            .unwrap()
            .iter()
            .find(|(id, _)| id == token)
            .map(|(_, s)| s.clone())
    }
}
pub type Servers = Arc<dyn Fn() -> Vec<Value> + Send + Sync>;
pub struct McpApps {
    servers: Servers,
    connections: AsyncMutex<HashMap<String, Arc<AsyncMutex<McpClient>>>>,
    resolved: AsyncMutex<HashMap<String, Value>>,
    pub documents: Arc<Documents>,
}
impl McpApps {
    pub fn new(servers: Servers) -> Self {
        Self {
            servers,
            connections: AsyncMutex::new(HashMap::new()),
            resolved: AsyncMutex::new(HashMap::new()),
            documents: Arc::default(),
        }
    }
    async fn connect(&self, server: &Value) -> Result<Arc<AsyncMutex<McpClient>>> {
        let id = server["id"].as_str().context("MCP server requires id")?;
        let mut connections = self.connections.lock().await;
        if let Some(c) = connections.get(id) {
            return Ok(c.clone());
        }
        let client = Arc::new(AsyncMutex::new(McpClient::connect(server).await?));
        connections.insert(id.into(), client.clone());
        Ok(client)
    }
    pub async fn resolve(&self, input: &Value) -> Result<Option<Value>> {
        let key = input.to_string();
        let mut cache = self.resolved.lock().await;
        if let Some(result) = cache.get(&key) {
            return Ok(Some(result.clone()));
        }
        let name = input
            .get("tool_name")
            .or_else(|| input.get("tool_title"))
            .and_then(Value::as_str);
        let hint = input["server_hint"].as_str().filter(|s| !s.is_empty());
        let mut matches = vec![];
        for server in (self.servers)() {
            if hint.is_some_and(|h| server["id"] != h && server["name"] != h) {
                continue;
            }
            let found = async {
                let client = self.connect(&server).await?;
                let list = client.lock().await.request("tools/list", json!({})).await?;
                let matched = find_tool(
                    name,
                    list["tools"]
                        .as_array()
                        .context("Invalid MCP tools/list response")?,
                    input["resource_uri"].as_str(),
                );
                Ok::<_, anyhow::Error>((client, matched))
            }
            .await;
            match found {
                Ok((client, Some(tool))) => matches.push((server, client, tool)),
                Ok(_) => {}
                Err(e) => eprintln!(
                    "! MCP App discovery failed for {}: {e:#}",
                    server["name"].as_str().unwrap_or("MCP server")
                ),
            }
        }
        if matches.len() != 1 {
            return Ok(None);
        }
        let (server, client, tool) = matches.remove(0);
        let uri = tool["resourceUri"].as_str().unwrap();
        let resource = client
            .lock()
            .await
            .request("resources/read", json!({"uri":uri}))
            .await?;
        let Some(content) = resource["contents"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|v| v["uri"] == uri && v["text"].is_string())
        else {
            return Ok(None);
        };
        if content["mimeType"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s != MIME)
        {
            return Ok(None);
        }
        let meta = content
            .pointer("/_meta/ui")
            .filter(|v| v.is_object() || v.is_array())
            .or_else(|| {
                resource
                    .pointer("/_meta/ui")
                    .filter(|v| v.is_object() || v.is_array())
            });
        let html = content["text"].as_str().unwrap();
        let mut result = json!({"server_id":server["id"],"resource_uri":uri,"html":html,"document_url":self.documents.register_app(html,meta.and_then(|m|m.get("csp")))?});
        if let Some(meta) = meta {
            result["meta"] = meta.clone()
        }
        cache.insert(key, result.clone());
        Ok(Some(result))
    }
    pub async fn request(&self, input: &Value) -> Result<Value> {
        let method = input["method"].as_str().unwrap_or("");
        ensure!(
            METHODS.contains(&method),
            "Unsupported MCP App method: {method}"
        );
        let server = (self.servers)()
            .into_iter()
            .find(|s| s["id"] == input["server_id"])
            .context("MCP App server is no longer configured")?;
        let client = self.connect(&server).await?;
        let result = client
            .lock()
            .await
            .request(
                method,
                input
                    .get("params")
                    .filter(|v| !v.is_null())
                    .cloned()
                    .unwrap_or(json!({})),
            )
            .await;
        result
    }
    pub async fn close(&self) {
        let connections = std::mem::take(&mut *self.connections.lock().await);
        self.resolved.lock().await.clear();
        for (_, client) in connections {
            client.lock().await.close().await;
        }
    }
}
struct StdioTransport {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    stderr: tokio::task::JoinHandle<()>,
}
impl Drop for StdioTransport {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        self.stderr.abort();
    }
}
struct HttpTransport {
    client: Client,
    url: String,
    headers: HeaderMap,
    session: Option<String>,
    version: Option<String>,
}
impl HttpTransport {
    fn request(&self, method: reqwest::Method) -> reqwest::RequestBuilder {
        let mut headers = HeaderMap::new();
        if let Some(session) = &self.session {
            headers.insert("mcp-session-id", HeaderValue::from_str(session).unwrap());
        }
        if let Some(version) = &self.version {
            headers.insert(
                "mcp-protocol-version",
                HeaderValue::from_str(version).unwrap(),
            );
        }
        headers.extend(self.headers.clone());
        self.client.request(method, &self.url).headers(headers)
    }
    async fn post(&mut self, value: &Value) -> Result<Response> {
        let response = self
            .request(reqwest::Method::POST)
            .header("Accept", "application/json, text/event-stream")
            .json(value)
            .send()
            .await?;
        if let Some(id) = response
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
        {
            self.session = Some(id.into())
        }
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            bail!("MCP HTTP error {status}: {text}")
        }
        Ok(response)
    }
}
struct SseReader {
    response: Response,
    decoder: SseDecoder,
    frames: VecDeque<SseFrame>,
    received: usize,
}
impl SseReader {
    fn new(response: Response) -> Self {
        Self {
            response,
            decoder: Default::default(),
            frames: VecDeque::new(),
            received: 0,
        }
    }
    async fn next(&mut self) -> Result<SseFrame> {
        loop {
            if let Some(frame) = self.frames.pop_front() {
                return Ok(frame);
            }
            let Some(bytes) = self.response.chunk().await? else {
                bail!("MCP event stream closed before response")
            };
            self.received += bytes.len();
            ensure!(
                self.received <= 64 * 1024 * 1024,
                "MCP response exceeds 64 MiB"
            );
            self.frames.extend(self.decoder.push(&bytes, false)?);
        }
    }
}
enum Transport {
    Stdio(StdioTransport),
    Http(HttpTransport),
    Sse {
        http: HttpTransport,
        events: SseReader,
    },
}
pub struct McpClient {
    transport: Transport,
    sequence: u64,
    pub server_info: Value,
}
impl McpClient {
    pub async fn connect(server: &Value) -> Result<Self> {
        let kind = server["type"].as_str().unwrap_or("http");
        let transport = if kind == "stdio" {
            let mut command = tokio::process::Command::new(
                server["command"]
                    .as_str()
                    .context("MCP command is required")?,
            );
            command.env_clear();
            let defaults: &[&str] = if cfg!(windows) {
                &[
                    "APPDATA",
                    "HOMEDRIVE",
                    "HOMEPATH",
                    "LOCALAPPDATA",
                    "PATH",
                    "PROCESSOR_ARCHITECTURE",
                    "SYSTEMDRIVE",
                    "SYSTEMROOT",
                    "TEMP",
                    "USERNAME",
                    "USERPROFILE",
                    "PROGRAMFILES",
                ]
            } else {
                &["HOME", "LOGNAME", "PATH", "SHELL", "TERM", "USER"]
            };
            for key in defaults {
                if let Ok(value) = std::env::var(key) {
                    if !value.starts_with("()") {
                        command.env(key, value);
                    }
                }
            }
            for row in server["env"].as_array().into_iter().flatten() {
                if let (Some(k), Some(v)) = (row["name"].as_str(), row["value"].as_str()) {
                    command.env(k, v);
                }
            }
            command
                .args(
                    server["args"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str),
                )
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            let mut child = command
                .spawn()
                .context("Starting MCP App companion server")?;
            let input = child.stdin.take().unwrap();
            let output = BufReader::new(child.stdout.take().unwrap());
            let mut stderr = child.stderr.take().unwrap();
            let stderr = tokio::spawn(async move {
                let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
            });
            Transport::Stdio(StdioTransport {
                child,
                input,
                output,
                stderr,
            })
        } else {
            let mut headers = HeaderMap::new();
            for row in server["headers"].as_array().into_iter().flatten() {
                let k = HeaderName::from_bytes(
                    row["name"]
                        .as_str()
                        .context("MCP header name is required")?
                        .as_bytes(),
                )?;
                let v = HeaderValue::from_str(
                    row["value"]
                        .as_str()
                        .context("MCP header value is required")?,
                )?;
                headers.append(k, v);
            }
            let mut http = HttpTransport {
                client: Client::builder()
                    .redirect(reqwest::redirect::Policy::limited(10))
                    .build()?,
                url: server["url"]
                    .as_str()
                    .context("MCP server URL is required")?
                    .into(),
                headers,
                session: None,
                version: None,
            };
            if kind == "sse" {
                let response = http
                    .request(reqwest::Method::GET)
                    .header("Accept", "text/event-stream")
                    .send()
                    .await?
                    .error_for_status()?;
                let mut events = SseReader::new(response);
                let endpoint = tokio::time::timeout(Duration::from_secs(60), async {
                    loop {
                        let frame = events.next().await?;
                        if frame.event == "endpoint" {
                            return Ok::<_, anyhow::Error>(frame.data);
                        }
                    }
                })
                .await??;
                let base = url::Url::parse(&http.url)?;
                let endpoint = base.join(&endpoint)?;
                ensure!(
                    endpoint.origin() == base.origin(),
                    "MCP SSE endpoint origin does not match server"
                );
                http.url = endpoint.to_string();
                Transport::Sse { http, events }
            } else {
                Transport::Http(http)
            }
        };
        let mut client = Self {
            transport,
            sequence: 0,
            server_info: Value::Null,
        };
        let result=client.request("initialize",json!({"protocolVersion":"2025-11-25","capabilities":capabilities(),"clientInfo":{"name":"Backchat MCP Apps Host","version":"0.0.1"}})).await?;
        let version = result["protocolVersion"]
            .as_str()
            .context("MCP initialize response requires protocolVersion")?;
        ensure!(
            [
                "2025-11-25",
                "2025-06-18",
                "2025-03-26",
                "2024-11-05",
                "2024-10-07"
            ]
            .contains(&version),
            "Server's protocol version is not supported: {version}"
        );
        if let Transport::Http(http) = &mut client.transport {
            http.version = Some(version.into())
        }
        client.server_info = result;
        client.notify("notifications/initialized", None).await?;
        Ok(client)
    }
    pub async fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.sequence;
        self.sequence += 1;
        let message = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        tokio::time::timeout(Duration::from_secs(60), self.exchange(message, true))
            .await
            .context("MCP App request timed out")?
    }
    async fn notify(&mut self, method: &str, params: Option<Value>) -> Result<()> {
        let mut message = json!({"jsonrpc":"2.0","method":method});
        if let Some(params) = params {
            message["params"] = params
        }
        self.exchange(message, false).await?;
        Ok(())
    }
    async fn exchange(&mut self, message: Value, expect: bool) -> Result<Value> {
        let id = message["id"].clone();
        let mut values = vec![];
        match &mut self.transport {
            Transport::Stdio(transport) => {
                let mut data = serde_json::to_vec(&message)?;
                data.push(b'\n');
                transport.input.write_all(&data).await?;
                transport.input.flush().await?;
                if !expect {
                    return Ok(Value::Null);
                }
                loop {
                    let mut bytes = vec![];
                    let n = transport.output.read_until(b'\n', &mut bytes).await?;
                    ensure!(n > 0, "MCP companion process closed before response");
                    ensure!(
                        bytes.len() <= 64 * 1024 * 1024,
                        "MCP response exceeds 64 MiB"
                    );
                    let value: Value = serde_json::from_slice(&bytes)?;
                    if let Some(result) = rpc_result(&value, &id)? {
                        return Ok(result);
                    }
                    if value.get("id").is_some() && value["method"].is_string() {
                        let response = server_request(&value);
                        let mut line = serde_json::to_vec(&response)?;
                        line.push(b'\n');
                        transport.input.write_all(&line).await?;
                    }
                }
            }
            Transport::Http(http) => {
                let mut response = http.post(&message).await?;
                if !expect {
                    return Ok(Value::Null);
                }
                if response.status() == reqwest::StatusCode::ACCEPTED {
                    // Accepted is an acknowledgement, never a completed tool result.
                    response = http
                        .request(reqwest::Method::GET)
                        .header("Accept", "text/event-stream")
                        .send()
                        .await?
                        .error_for_status()?;
                }
                if response
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|s| s.contains("text/event-stream"))
                {
                    let mut stream = SseReader::new(response);
                    loop {
                        let frame = stream.next().await?;
                        if frame.event.is_empty() || frame.event == "message" {
                            let value: Value = serde_json::from_str(&frame.data)?;
                            if let Some(result) = rpc_result(&value, &id)? {
                                return Ok(result);
                            }
                            if value["method"].is_string() && value.get("id").is_some() {
                                http.post(&server_request(&value)).await?;
                            }
                        }
                    }
                } else {
                    let bytes = response.bytes().await?;
                    ensure!(
                        bytes.len() <= 64 * 1024 * 1024,
                        "MCP response exceeds 64 MiB"
                    );
                    let value: Value = serde_json::from_slice(&bytes)?;
                    if let Some(rows) = value.as_array() {
                        values.extend(rows.clone())
                    } else {
                        values.push(value)
                    }
                }
            }
            Transport::Sse { http, events } => {
                http.post(&message).await?;
                if !expect {
                    return Ok(Value::Null);
                }
                loop {
                    let frame = events.next().await?;
                    if frame.event.is_empty() || frame.event == "message" {
                        let value: Value = serde_json::from_str(&frame.data)?;
                        if let Some(result) = rpc_result(&value, &id)? {
                            return Ok(result);
                        }
                        if value["method"].is_string() && value.get("id").is_some() {
                            http.post(&server_request(&value)).await?;
                        }
                    }
                }
            }
        }
        for value in values {
            if let Some(result) = rpc_result(&value, &id)? {
                return Ok(result);
            }
        }
        bail!("MCP response did not match request ID")
    }
    pub async fn close(&mut self) {
        if let Transport::Stdio(transport) = &mut self.transport {
            let _ = transport.input.shutdown().await;
            if tokio::time::timeout(Duration::from_secs(1), transport.child.wait())
                .await
                .is_err()
            {
                let _ = transport.child.kill().await;
            }
        }
    }
}
fn rpc_result(value: &Value, id: &Value) -> Result<Option<Value>> {
    if value.get("id") != Some(id) || value["method"].is_string() {
        return Ok(None);
    }
    if let Some(error) = value.get("error") {
        bail!(
            "MCP error {}: {}",
            error["code"],
            error["message"].as_str().unwrap_or("Unknown error")
        )
    }
    Ok(value.get("result").cloned())
}
fn server_request(value: &Value) -> Value {
    if value["method"] == "ping" {
        json!({"jsonrpc":"2.0","id":value["id"],"result":{}})
    } else {
        json!({"jsonrpc":"2.0","id":value["id"],"error":{"code":-32601,"message":"Method not found"}})
    }
}
