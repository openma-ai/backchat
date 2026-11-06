//! Cursor Cloud v1 HTTP client, v0 history fallback and rate-limited repository cache.
use crate::{openma_account::OpenmaConnection, openma_cloud::segment};
use anyhow::{Result, anyhow};
use base64::{Engine as _, engine::general_purpose};
use chrono::Utc;
use reqwest::{Method, Response};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::sync::watch;
#[derive(Debug, Clone)]
pub struct CursorRequestError {
    pub status: Option<u16>,
    pub code: Option<String>,
    pub message: String,
}
impl CursorRequestError {
    pub fn new(status: Option<u16>, code: Option<&str>, message: impl Into<String>) -> Self {
        Self {
            status,
            code: code.map(str::to_owned),
            message: message.into(),
        }
    }
    pub fn busy(&self) -> bool {
        self.status == Some(409) && self.code.as_deref() == Some("agent_busy")
    }
    pub fn definitely_rejected(&self) -> bool {
        self.status
            .is_some_and(|s| [400, 401, 403, 404, 405, 413, 415, 422].contains(&s))
    }
}
impl fmt::Display for CursorRequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}
impl std::error::Error for CursorRequestError {}
type RepositoryResult = std::result::Result<Vec<Value>, CursorRequestError>;
#[derive(Clone, Default)]
struct RepositoryEntry {
    at: i64,
    items: Vec<Value>,
    fetches: Vec<i64>,
    pending: Option<watch::Receiver<Option<RepositoryResult>>>,
}
static REPOSITORIES: OnceLock<Mutex<HashMap<String, RepositoryEntry>>> = OnceLock::new();
fn repositories() -> &'static Mutex<HashMap<String, RepositoryEntry>> {
    REPOSITORIES.get_or_init(Default::default)
}
pub fn reset_cursor_repository_cache() {
    repositories().lock().unwrap().clear();
}
pub fn cursor_cloud_root(base: &str) -> String {
    let base = base.trim().trim_end_matches('/');
    if base.len() >= 3 && base[base.len() - 3..].eq_ignore_ascii_case("/v1") {
        base[..base.len() - 3].into()
    } else {
        base.into()
    }
}
pub fn cursor_cloud_authorization(key: &str) -> String {
    format!(
        "Basic {}",
        general_purpose::STANDARD.encode(format!("{key}:"))
    )
}
fn copy_strings(input: &Value, keys: &[&str], output: &mut Value) {
    for k in keys {
        if input[k].is_string() {
            output[k] = input[k].clone();
        }
    }
}
pub fn cursor_agent_from(input: &Value) -> Option<Value> {
    let id = input["id"].as_str()?;
    let mut out = json!({"id":id,"status":input["status"].as_str().unwrap_or("ACTIVE"),"createdAt":input["createdAt"].as_str().unwrap_or("1970-01-01T00:00:00.000Z"),"updatedAt":input["updatedAt"].as_str().unwrap_or("1970-01-01T00:00:00.000Z")});
    copy_strings(input, &["name", "url", "latestRunId"], &mut out);
    if input["env"].is_object() {
        let mut env = json!({});
        copy_strings(&input["env"], &["type", "name"], &mut env);
        out["env"] = env;
    }
    if let Some(repos) = input["repos"].as_array() {
        out["repos"] = json!(
            repos
                .iter()
                .filter(|r| r.is_object())
                .map(|r| {
                    let mut r1 = json!({});
                    copy_strings(r, &["url", "startingRef"], &mut r1);
                    r1
                })
                .collect::<Vec<_>>()
        );
    }
    Some(out)
}
pub fn cursor_run_from(input: &Value) -> Option<Value> {
    let id = input["id"].as_str()?;
    let mut out = json!({"id":id,"status":input["status"].as_str().unwrap_or("")});
    copy_strings(
        input,
        &["agentId", "createdAt", "updatedAt", "result"],
        &mut out,
    );
    if input["durationMs"].is_number() {
        out["durationMs"] = input["durationMs"].clone();
    }
    if let Some(branches) = input["git"]["branches"].as_array() {
        out["git"] = json!({"branches":branches.iter().filter(|b|b.is_object()).map(|b|{let mut value=json!({});copy_strings(b,&["repoUrl","branch","prUrl"],&mut value);value}).collect::<Vec<_>>()});
    }
    Some(out)
}
#[derive(Clone)]
pub struct CursorCloudClient {
    connection: OpenmaConnection,
    client: reqwest::Client,
    on_unauthorized: Option<Arc<dyn Fn() + Send + Sync>>,
    min_interval_ms: i64,
    hour_max: usize,
}
impl CursorCloudClient {
    pub fn new(connection: OpenmaConnection) -> Self {
        Self {
            connection,
            client: reqwest::Client::new(),
            on_unauthorized: None,
            min_interval_ms: 60000,
            hour_max: 30,
        }
    }
    pub fn on_unauthorized(mut self, notify: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.on_unauthorized = Some(notify);
        self
    }
    pub fn repository_limits(mut self, min_interval_ms: i64, hour_max: usize) -> Self {
        self.min_interval_ms = min_interval_ms;
        self.hour_max = hour_max;
        self
    }
    pub async fn response(
        &self,
        path: &str,
        method: Method,
        body: Option<&Value>,
        headers: &[(&str, &str)],
    ) -> Result<Response> {
        let mut request = self
            .client
            .request(
                method,
                format!("{}{}", cursor_cloud_root(&self.connection.base_url), path),
            )
            .header(
                "Authorization",
                cursor_cloud_authorization(&self.connection.api_key),
            );
        if let Some(body) = body {
            request = request.json(body);
        }
        if !headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("accept"))
        {
            request = request.header("Accept", "application/json");
        }
        for (k, v) in headers {
            request = request.header(*k, *v);
        }
        request.send().await.map_err(|_| {
            CursorRequestError::new(None, None, "Cursor Cloud connection interrupted").into()
        })
    }
    async fn error_from(&self, response: Response) -> CursorRequestError {
        let status = response.status().as_u16();
        let code = response
            .json::<Value>()
            .await
            .ok()
            .and_then(|b| b["error"]["code"].as_str().map(str::to_owned));
        if status == 401 {
            if let Some(notify) = &self.on_unauthorized {
                notify();
            }
        }
        let busy = status == 409 && code.as_deref() == Some("agent_busy");
        let message = if busy {
            "Cursor Cloud Agent is still running".into()
        } else {
            format!(
                "Cursor Cloud request failed ({status}{})",
                code.as_ref().map(|c| format!(" {c}")).unwrap_or_default()
            )
        };
        CursorRequestError {
            status: Some(status),
            code,
            message,
        }
    }
    pub async fn read(&self, response: Response) -> Result<Value> {
        if !response.status().is_success() {
            return Err(self.error_from(response).await.into());
        }
        if response.status().as_u16() == 204 {
            return Ok(Value::Null);
        }
        let status = response.status().as_u16();
        let text = response.text().await.map_err(|_| {
            CursorRequestError::new(None, None, "Cursor Cloud connection interrupted")
        })?;
        if text.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|_| {
            CursorRequestError::new(
                Some(status),
                Some("validation_error"),
                "Cursor Cloud returned an unreadable response",
            )
            .into()
        })
    }
    pub async fn json(&self, path: &str, method: Method, body: Option<&Value>) -> Result<Value> {
        self.read(self.response(path, method, body, &[]).await?)
            .await
    }
    pub async fn list_models(&self) -> Result<Vec<Value>> {
        let value = self.json("/v1/models", Method::GET, None).await?;
        Ok(value["items"].as_array().into_iter().flatten().filter_map(|m|m["id"].as_str().map(|id|json!({"id":id,"name":m["displayName"].as_str().filter(|s|!s.is_empty()).unwrap_or(id)}))).collect())
    }
    pub async fn list_repositories(&self, wait_ms: u64) -> Result<Vec<Value>> {
        let key = format!(
            "{}\n{}",
            cursor_cloud_root(&self.connection.base_url),
            self.connection.api_key
        );
        let now = Utc::now().timestamp_millis();
        let (mut pending, stale) = {
            let mut cache = repositories().lock().unwrap();
            let entry = cache.entry(key.clone()).or_default();
            entry.fetches.retain(|at| now - *at < 3600000);
            if now - entry.at < self.min_interval_ms {
                return Ok(entry.items.clone());
            }
            if entry.fetches.len() >= self.hour_max {
                return Ok(entry.items.clone());
            }
            if entry.pending.is_none() {
                let (tx, rx) = watch::channel(None);
                entry.pending = Some(rx);
                let client = self.clone();
                let task_key = key.clone();
                tokio::spawn(async move {
                    let result = client
                        .json("/v1/repositories", Method::GET, None)
                        .await
                        .map(|v| {
                            v["items"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|r| r["url"].as_str().map(|url| json!({"url":url})))
                                .collect::<Vec<_>>()
                        });
                    let stamp = Utc::now().timestamp_millis();
                    let result = {
                        let mut cache = repositories().lock().unwrap();
                        let entry = cache.entry(task_key).or_default();
                        entry.fetches.push(stamp);
                        entry.fetches.retain(|at| stamp - *at < 3600000);
                        entry.pending = None;
                        match result {
                            Ok(items) => {
                                entry.at = stamp;
                                entry.items = items.clone();
                                Ok(items)
                            }
                            Err(e) => {
                                let e = e.downcast::<CursorRequestError>().unwrap_or_else(|_| {
                                    CursorRequestError::new(
                                        None,
                                        None,
                                        "Cursor Cloud connection interrupted",
                                    )
                                });
                                if e.status == Some(429) {
                                    entry.at = stamp;
                                    Ok(entry.items.clone())
                                } else {
                                    Err(e)
                                }
                            }
                        }
                    };
                    tx.send_replace(Some(result));
                });
            }
            (entry.pending.as_ref().unwrap().clone(), entry.items.clone())
        };
        let work = async {
            loop {
                let result = pending.borrow().clone();
                if let Some(result) = result {
                    return result.map_err(Into::into);
                }
                pending
                    .changed()
                    .await
                    .map_err(|_| anyhow!("Cursor Cloud connection interrupted"))?;
            }
        };
        if wait_ms == 0 {
            work.await
        } else {
            match tokio::time::timeout(Duration::from_millis(wait_ms), work).await {
                Ok(r) => r,
                Err(_) => Ok(stale),
            }
        }
    }
    async fn pages(&self, path: &str, agent: bool) -> Result<Vec<Value>> {
        let mut all = vec![];
        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let path = format!(
                "{path}?limit=100{}",
                cursor
                    .as_ref()
                    .map(|c| format!("&cursor={}", segment(c)))
                    .unwrap_or_default()
            );
            let value = self.json(&path, Method::GET, None).await?;
            all.extend(
                value["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(if agent {
                        cursor_agent_from
                    } else {
                        cursor_run_from
                    }),
            );
            cursor = value["nextCursor"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        Ok(all)
    }
    pub async fn list_agents(&self) -> Result<Vec<Value>> {
        self.pages("/v1/agents", true).await
    }
    pub async fn get_agent(&self, id: &str) -> Result<Option<Value>> {
        let response = self
            .response(
                &format!("/v1/agents/{}", segment(id)),
                Method::GET,
                None,
                &[],
            )
            .await?;
        if response.status().as_u16() == 404 {
            return Ok(None);
        }
        Ok(cursor_agent_from(&self.read(response).await?))
    }
    pub async fn create_agent(&self, body: &Value) -> Result<Value> {
        let payload = self.json("/v1/agents", Method::POST, Some(body)).await?;
        let agent = cursor_agent_from(&payload["agent"]);
        let run = cursor_run_from(&payload["run"]);
        if agent.is_none() || run.is_none() {
            return Err(CursorRequestError::new(
                None,
                Some("validation_error"),
                "Cursor Cloud did not return an agent and run",
            )
            .into());
        }
        Ok(json!({"agent":agent,"run":run}))
    }
    pub async fn create_run(&self, id: &str, text: &str) -> Result<Value> {
        let payload = self
            .json(
                &format!("/v1/agents/{}/runs", segment(id)),
                Method::POST,
                Some(&json!({"prompt":{"text":text}})),
            )
            .await?;
        cursor_run_from(&payload["run"]).ok_or_else(|| {
            CursorRequestError::new(
                None,
                Some("validation_error"),
                "Cursor Cloud did not return a run",
            )
            .into()
        })
    }
    pub async fn cancel_run(&self, id: &str, run: &str) -> Result<()> {
        self.json(
            &format!("/v1/agents/{}/runs/{}/cancel", segment(id), segment(run)),
            Method::POST,
            None,
        )
        .await?;
        Ok(())
    }
    pub async fn get_run(&self, id: &str, run: &str) -> Result<Value> {
        let payload = self
            .json(
                &format!("/v1/agents/{}/runs/{}", segment(id), segment(run)),
                Method::GET,
                None,
            )
            .await?;
        cursor_run_from(&payload).ok_or_else(|| {
            CursorRequestError::new(
                None,
                Some("validation_error"),
                "Cursor Cloud did not return a run",
            )
            .into()
        })
    }
    pub async fn list_runs(&self, id: &str) -> Result<Vec<Value>> {
        self.pages(&format!("/v1/agents/{}/runs", segment(id)), false)
            .await
    }
    pub async fn conversation(&self, id: &str) -> Result<Option<Vec<Value>>> {
        let response = self
            .response(
                &format!("/v0/agents/{}/conversation", segment(id)),
                Method::GET,
                None,
                &[],
            )
            .await?;
        if [404, 410, 501].contains(&response.status().as_u16()) {
            return Ok(None);
        }
        let body = self.read(response).await?;
        Ok(Some(
            body["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| v["type"].is_string())
                .map(|v| {
                    let mut out = json!({"type":v["type"]});
                    if v["text"].is_string() {
                        out["text"] = v["text"].clone();
                    }
                    out
                })
                .collect(),
        ))
    }
    pub async fn open_run_stream(
        &self,
        id: &str,
        run: &str,
        last_id: Option<&str>,
    ) -> Result<Response> {
        let mut headers = vec![("Accept", "text/event-stream")];
        if let Some(id) = last_id.filter(|s| !s.is_empty()) {
            headers.push(("Last-Event-ID", id));
        }
        let response = self
            .response(
                &format!("/v1/agents/{}/runs/{}/stream", segment(id), segment(run)),
                Method::GET,
                None,
                &headers,
            )
            .await?;
        if response.status().as_u16() == 401 {
            if let Some(notify) = &self.on_unauthorized {
                notify();
            }
            return Err(CursorRequestError::new(
                Some(401),
                Some("unauthorized"),
                "Cursor Cloud request failed (401 unauthorized)",
            )
            .into());
        }
        Ok(response)
    }
}
pub fn parse_cursor_sse_frame(raw: &str) -> Option<Value> {
    let mut name = None;
    let mut id = None;
    let mut data = vec![];
    let mut saw = false;
    for line in raw.split('\n') {
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => {
                name = Some(value);
                saw = true
            }
            "id" => {
                if !value.is_empty() {
                    id = Some(value)
                }
                saw = true
            }
            "data" => {
                data.push(value);
                saw = true
            }
            _ => {}
        }
    }
    if !saw {
        return None;
    }
    let text = data.join("\n");
    let data = if text.is_empty() {
        json!({})
    } else {
        serde_json::from_str(&text).unwrap_or(json!(text))
    };
    let mut out = json!({"event":name.filter(|s|!s.is_empty()).unwrap_or("message"),"data":data});
    if let Some(id) = id {
        out["id"] = json!(id);
    }
    Some(out)
}
#[derive(Default)]
pub struct CursorSseDecoder {
    bytes: Vec<u8>,
    lines: Vec<String>,
}
impl CursorSseDecoder {
    pub fn push(&mut self, bytes: &[u8], eof: bool) -> Vec<Value> {
        self.bytes.extend_from_slice(bytes);
        let mut out = vec![];
        while let Some(i) = self.bytes.iter().position(|b| *b == b'\r' || *b == b'\n') {
            if self.bytes[i] == b'\r' && i + 1 == self.bytes.len() && !eof {
                break;
            }
            let n = i + if self.bytes[i] == b'\r' && self.bytes.get(i + 1) == Some(&b'\n') {
                2
            } else {
                1
            };
            let line = String::from_utf8_lossy(&self.bytes[..i]).to_string();
            self.bytes.drain(..n);
            if line.is_empty() {
                if let Some(event) = parse_cursor_sse_frame(&self.lines.join("\n")) {
                    out.push(event)
                }
                self.lines.clear();
            } else {
                self.lines.push(line);
            }
        }
        if eof {
            if !self.bytes.is_empty() {
                self.lines
                    .push(String::from_utf8_lossy(&self.bytes).to_string());
                self.bytes.clear();
            }
            if let Some(event) = parse_cursor_sse_frame(&self.lines.join("\n")) {
                out.push(event)
            }
            self.lines.clear();
        }
        out
    }
}
pub fn cursor_repository_url(remote: &str) -> Option<String> {
    let trimmed = remote.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if let Some(rest) = trimmed.strip_prefix("git@") {
        let (host, path) = rest.split_once(':')?;
        format!("https://{host}/{path}")
    } else if trimmed.starts_with("ssh://") || trimmed.starts_with("git://") {
        let parsed = url::Url::parse(trimmed).ok()?;
        format!("https://{}{}", parsed.host_str()?, parsed.path())
    } else {
        trimmed.into()
    };
    let parsed = url::Url::parse(&candidate).ok()?;
    if !matches!(parsed.scheme(), "https" | "http")
        || parsed.host_str().is_none()
        || parsed.path() == "/"
    {
        return None;
    }
    let path = parsed.path();
    let path = if path.len() >= 4 && path[path.len() - 4..].eq_ignore_ascii_case(".git") {
        &path[..path.len() - 4]
    } else {
        path
    };
    let path = path.strip_suffix('/').unwrap_or(path);
    Some(format!(
        "{}://{}{}{}",
        parsed.scheme(),
        parsed.host_str()?,
        parsed.port().map(|p| format!(":{p}")).unwrap_or_default(),
        path
    ))
}
