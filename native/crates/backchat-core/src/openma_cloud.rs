//! HTTP and SSE transport for the original OpenMA v1/managed-agents protocol.
//! Mutations are sent once. A lost response remains uncertain and is reconciled from history.
use crate::openma_account::OpenmaConnection;
use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, SecondsFormat};
use futures_util::StreamExt;
use reqwest::{Method, Response};
use serde_json::{Value, json};
use std::{fmt, sync::Arc, time::Duration};
use tokio::sync::watch;
pub const SETTLE_ONLY_MESSAGE: &str = "OpenMA is waiting on a tool action. Approve or answer it, then send again. Your message was not queued.";
pub const CONNECTION_MESSAGE: &str =
    "OpenMA connection interrupted. Refresh the task before retrying an action.";
#[derive(Debug)]
pub struct OpenmaRequestError {
    pub status: Option<u16>,
    pub message: String,
}
impl OpenmaRequestError {
    pub fn definitely_rejected(&self) -> bool {
        self.status
            .is_some_and(|s| [400, 401, 403, 404, 405, 413, 415, 422, 429].contains(&s))
    }
}
impl fmt::Display for OpenmaRequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}
impl std::error::Error for OpenmaRequestError {}
#[derive(Clone)]
pub struct OpenmaCloud {
    connection: OpenmaConnection,
    client: reqwest::Client,
    on_unauthorized: Option<Arc<dyn Fn() + Send + Sync>>,
}
impl OpenmaCloud {
    pub fn new(connection: OpenmaConnection) -> Result<Self> {
        Ok(Self {
            connection,
            client: reqwest::Client::builder().build()?,
            on_unauthorized: None,
        })
    }
    pub fn on_unauthorized(mut self, callback: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.on_unauthorized = Some(callback);
        self
    }
    pub fn connection(&self) -> &OpenmaConnection {
        &self.connection
    }
    fn build(
        &self,
        method: Method,
        path: &str,
        query: &[(String, String)],
        body: Option<&Value>,
        key: Option<&str>,
    ) -> Result<reqwest::RequestBuilder> {
        if self.connection.provider.is_some() {
            bail!("Direct agent connections require their provider transport")
        }
        let mut req = self
            .client
            .request(
                method,
                format!("{}{}", self.connection.base_url.trim_end_matches('/'), path),
            )
            .header("x-api-key", &self.connection.api_key)
            .header("anthropic-version", "2023-06-01");
        if !self.connection.workspace_id.is_empty() {
            req = req.header("x-active-tenant", &self.connection.workspace_id);
        }
        if path.contains("beta=true") {
            req = req.header(
                "anthropic-beta",
                if path.starts_with("/v1/files/") {
                    "files-api-2025-04-14"
                } else {
                    "managed-agents-2026-04-01"
                },
            );
        }
        if let Some(key) = key {
            req = req.header("Idempotency-Key", key);
        }
        if let Some(body) = body {
            req = req.json(body);
        }
        Ok(req.query(query))
    }
    async fn checked(&self, response: Response) -> Result<Response> {
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status().as_u16();
        if status == 401 {
            if let Some(notify) = &self.on_unauthorized {
                notify();
            }
        }
        let body = if status == 400 {
            response.text().await.unwrap_or_default()
        } else {
            String::new()
        };
        let message = if status == 401 {
            "OpenMA authorization expired. Sign in again.".into()
        } else if status == 400
            && body
                .to_lowercase()
                .contains("only settle events are accepted")
        {
            SETTLE_ONLY_MESSAGE.into()
        } else {
            format!(
                "OpenMA request failed ({status}). Refresh the task to check its current state."
            )
        };
        Err(OpenmaRequestError {
            status: Some(status),
            message,
        }
        .into())
    }
    pub(crate) async fn response(
        &self,
        method: Method,
        path: &str,
        query: &[(String, String)],
        body: Option<&Value>,
        key: Option<&str>,
    ) -> Result<Response> {
        let request = self.build(method, path, query, body, key)?;
        let response = tokio::time::timeout(Duration::from_secs(30), request.send())
            .await
            .map_err(|_| anyhow!(CONNECTION_MESSAGE))?
            .map_err(|_| anyhow!(CONNECTION_MESSAGE))?;
        self.checked(response).await
    }
    pub async fn request_json(
        &self,
        method: Method,
        path: &str,
        query: &[(String, String)],
        body: Option<&Value>,
    ) -> Result<Value> {
        let work = async {
            let response = self.response(method, path, query, body, None).await?;
            let bytes = response
                .bytes()
                .await
                .map_err(|_| anyhow!(CONNECTION_MESSAGE))?;
            if bytes.is_empty() {
                Ok(Value::Null)
            } else {
                serde_json::from_slice(&bytes).map_err(|_| anyhow!(CONNECTION_MESSAGE))
            }
        };
        tokio::time::timeout(Duration::from_secs(30), work)
            .await
            .map_err(|_| anyhow!(CONNECTION_MESSAGE))?
    }
    pub async fn list_all(&self, path: &str, query: &[(String, String)]) -> Result<Vec<Value>> {
        let mut rows = vec![];
        let mut query = query.to_vec();
        loop {
            let page = self.request_json(Method::GET, path, &query, None).await?;
            let data = page["data"].as_array().cloned().unwrap_or_default();
            let cursor = page["next_page"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            rows.extend(data);
            if cursor.is_none() {
                return Ok(rows);
            }
            query.retain(|(k, _)| k != "page");
            query.push(("page".into(), cursor.unwrap()));
        }
    }
    pub async fn list_sessions(&self) -> Result<Vec<Value>> {
        self.list_all("/v1/sessions?beta=true", &[]).await
    }
    pub async fn retrieve_session(&self, id: &str) -> Result<Value> {
        self.request_json(
            Method::GET,
            &format!("/v1/sessions/{}?beta=true", segment(id)),
            &[],
            None,
        )
        .await
    }
    pub async fn update_session(&self, id: &str, title: &str) -> Result<Value> {
        self.request_json(
            Method::POST,
            &format!("/v1/sessions/{}?beta=true", segment(id)),
            &[],
            Some(&json!({"title":title})),
        )
        .await
    }
    pub async fn create_remote_session(&self, input: &Value) -> Result<Value> {
        let mut body = json!({"agent":input["agentId"],"environment_id":input["environmentId"],"title":input["title"].as_str().unwrap_or("")});
        if let Some(m) = input.get("metadata") {
            body["metadata"] = m.clone();
        }
        self.request_json(Method::POST, "/v1/sessions?beta=true", &[], Some(&body))
            .await
    }
    pub async fn create_session(&self, input: &Value) -> Result<Value> {
        let session = self.create_remote_session(input).await?;
        let id = session["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("OpenMA did not return a session ID")?;
        Ok(json!({"sessionId":id}))
    }
    pub async fn send_message(&self, id: &str, text: &str) -> Result<Vec<Value>> {
        let body =
            json!({"events":[{"type":"user.message","content":[{"type":"text","text":text}]}]});
        let response = self
            .response(
                Method::POST,
                &format!("/v1/sessions/{}/events?beta=true", segment(id)),
                &[],
                Some(&body),
                None,
            )
            .await?;
        if matches!(response.status().as_u16(), 202 | 204) {
            return Ok(vec![]);
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|_| anyhow!(CONNECTION_MESSAGE))?;
        if bytes.is_empty() {
            return Ok(vec![]);
        }
        let body: Value =
            serde_json::from_slice(&bytes).map_err(|_| anyhow!(CONNECTION_MESSAGE))?;
        Ok(body["data"].as_array().cloned().unwrap_or_default())
    }
    pub async fn send_event(
        &self,
        id: &str,
        event: &Value,
        idempotency: Option<&str>,
    ) -> Result<()> {
        self.response(
            Method::POST,
            &format!("/v1/sessions/{}/events?beta=true", segment(id)),
            &[],
            Some(&json!({"events":[event]})),
            idempotency,
        )
        .await?;
        Ok(())
    }
    pub async fn interrupt(&self, id: &str, thread: Option<&str>) -> Result<()> {
        let mut event = json!({"type":"user.interrupt"});
        if let Some(thread) = thread.filter(|s| !s.is_empty()) {
            event["session_thread_id"] = json!(thread);
        }
        self.send_event(id, &event, None).await
    }
    pub async fn history(&self, id: &str) -> Result<Vec<Value>> {
        let rows = self
            .list_all(
                &format!("/v1/sessions/{}/events?beta=true", segment(id)),
                &[
                    ("order".into(), "asc".into()),
                    ("limit".into(), "100".into()),
                ],
            )
            .await?;
        Ok(rows.into_iter().map(normalize_history_event).collect())
    }
    pub async fn stream<F, C>(
        &self,
        id: &str,
        cancelled: Option<watch::Receiver<bool>>,
        on_connected: C,
        mut emit: F,
    ) -> Result<()>
    where
        F: FnMut(Value),
        C: FnOnce(),
    {
        let work = async {
            let response = self
                .response(
                    Method::GET,
                    &format!("/v1/sessions/{}/events/stream?beta=true", segment(id)),
                    &[
                        ("include".into(), "chunks".into()),
                        ("event_deltas[]".into(), "agent.message".into()),
                        ("event_deltas[]".into(), "agent.thinking".into()),
                    ],
                    None,
                    None,
                )
                .await?;
            on_connected();
            let mut stream = response.bytes_stream();
            let mut decoder = SseDecoder::default();
            while let Some(chunk) = stream.next().await {
                let bytes = chunk.map_err(|_| anyhow!(CONNECTION_MESSAGE))?;
                for frame in decoder.push(&bytes, false)? {
                    if let Some(event) = frame_event(frame)? {
                        emit(event);
                    }
                }
            }
            for frame in decoder.push(&[], true)? {
                if let Some(event) = frame_event(frame)? {
                    emit(event);
                }
            }
            Ok(())
        };
        if let Some(mut cancelled) = cancelled {
            if *cancelled.borrow() {
                return Ok(());
            }
            tokio::select! {result=work=>result,_=async{while !*cancelled.borrow(){if cancelled.changed().await.is_err(){std::future::pending::<()>().await;}}}=>Ok(())}
        } else {
            work.await
        }
    }
    pub async fn catalog(&self, machine_id: Option<&str>) -> Result<Value> {
        let runtimes = async {
            if self.connection.can_manage_runtimes == Some(false) {
                Ok(json!({"runtimes":[]}))
            } else {
                self.request_json(Method::GET, "/v1/oma/runtimes", &[], None)
                    .await
            }
        };
        let (runtimes, agents, envs) = tokio::try_join!(
            runtimes,
            self.list_all("/v1/agents?beta=true", &[]),
            self.list_all("/v1/environments?beta=true", &[])
        )?;
        let runners:Vec<Value>=runtimes["runtimes"].as_array().into_iter().flatten().map(|r|{let harnesses:Vec<Value>=r["agents"].as_array().into_iter().flatten().map(|h|{let bindings:Vec<Value>=agents.iter().filter(|a|a["_oma"]["runtime_binding"]["runtime_id"]==r["id"]&&a["_oma"]["runtime_binding"]["acp_agent_id"]==h["id"]).map(|a|json!({"id":a["id"],"name":a["name"]})).collect();json!({"id":h["id"],"bindings":bindings})}).collect();json!({"id":r["id"],"machineId":r["machine_id"],"name":r["hostname"],"status":if r["status"]=="online"{"online"}else{"offline"},"isLocal":machine_id.is_some_and(|id|r["machine_id"]==id),"agents":harnesses})}).collect();
        let cloud_agents: Vec<Value> = agents
            .iter()
            .filter(|a| a["_oma"]["runtime_binding"].is_null())
            .map(|a| json!({"id":a["id"],"name":a["name"]}))
            .collect();
        let environments:Vec<Value>=envs.iter().filter(|e|matches!(e["config"]["type"].as_str(),Some("cloud"|"self_hosted"))&&e["archived_at"].as_str().is_none_or(str::is_empty)).map(|e|{let mut out=json!({"id":e["id"],"name":e.get("name").filter(|n|!n.is_null()).unwrap_or(&e["id"]),"type":e["config"]["type"],"runtimeId":if e["config"]["type"]=="self_hosted"{e["metadata"]["backchat.runtime_id"].as_str()}else{None}});if let Some(project)=e["metadata"]["backchat.project_name"].as_str(){out["projectName"]=json!(project);}out}).collect();
        Ok(json!({"runners":runners,"cloudAgents":cloud_agents,"environments":environments}))
    }
}
pub fn segment(id: &str) -> String {
    url::form_urlencoded::byte_serialize(id.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}
pub fn normalize_history_event(mut raw: Value) -> Value {
    if raw["data"].is_object() && raw["ts"].is_number() {
        let mut data = raw["data"].take();
        data["type"] = raw["type"].clone();
        if let Some(seq) = raw.get("seq") {
            data["seq"] = seq.clone();
        }
        if data["processed_at"].is_null() {
            if let Some(ts) = raw["ts"].as_i64().and_then(DateTime::from_timestamp_millis) {
                data["processed_at"] = json!(ts.to_rfc3339_opts(SecondsFormat::Millis, true));
            }
        }
        data
    } else {
        raw
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct SseFrame {
    pub event: String,
    pub data: String,
}
#[derive(Default)]
pub struct SseDecoder {
    buffer: Vec<u8>,
    event: String,
    data: Vec<String>,
}
impl SseDecoder {
    pub fn push(&mut self, bytes: &[u8], eof: bool) -> Result<Vec<SseFrame>> {
        self.buffer.extend_from_slice(bytes);
        let mut frames = vec![];
        loop {
            let split = self.buffer.iter().position(|b| *b == b'\r' || *b == b'\n');
            let Some(index) = split else { break };
            if self.buffer[index] == b'\r' && index + 1 == self.buffer.len() && !eof {
                break;
            }
            let count = index
                + if self.buffer[index] == b'\r' && self.buffer.get(index + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
            let line = String::from_utf8_lossy(&self.buffer[..index]).into_owned();
            self.buffer.drain(..count);
            self.line(&line, &mut frames);
        }
        if eof && !self.buffer.is_empty() {
            let line = String::from_utf8_lossy(&self.buffer).into_owned();
            self.buffer.clear();
            self.line(&line, &mut frames);
        }
        Ok(frames)
    }
    fn line(&mut self, line: &str, frames: &mut Vec<SseFrame>) {
        if line.is_empty() {
            if !self.data.is_empty() {
                frames.push(SseFrame {
                    event: std::mem::take(&mut self.event),
                    data: std::mem::take(&mut self.data).join("\n"),
                });
            } else {
                self.event.clear();
            }
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (key, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match key {
            "event" => self.event = value.into(),
            "data" => self.data.push(value.into()),
            _ => {}
        }
    }
}
fn frame_event(frame: SseFrame) -> Result<Option<Value>> {
    if frame.event == "ping" || frame.data.is_empty() || frame.data == "[DONE]" {
        return Ok(None);
    }
    if frame.event == "error" {
        bail!(CONNECTION_MESSAGE)
    }
    let event: Value =
        serde_json::from_str(&frame.data).map_err(|_| anyhow!(CONNECTION_MESSAGE))?;
    Ok(event["type"].as_str().map(|_| event.clone()))
}
