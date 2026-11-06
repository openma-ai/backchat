//! Direct Anthropic Managed Agents, OpenAI Agents and Cursor Cloud transports.
use crate::{
    cursor_cloud::CursorCloudRuntime,
    openma_account::OpenmaConnection,
    openma_cloud::{SseDecoder, segment},
    protocol,
};
use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, SecondsFormat, Utc};
use futures_util::StreamExt;
use reqwest::{Method, Response};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::watch;
#[derive(Default)]
struct ManagedState {
    turn_id: Option<String>,
    stream_index: u64,
}
#[derive(Clone)]
pub struct DirectAgentRuntime {
    connection: OpenmaConnection,
    client: reqwest::Client,
    on_unauthorized: Option<Arc<dyn Fn() + Send + Sync>>,
    managed: Arc<Mutex<ManagedState>>,
    cursor: Option<CursorCloudRuntime>,
    clock: Arc<dyn Fn() -> String + Send + Sync>,
}
fn current_time() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
fn error(status: Option<u16>) -> anyhow::Error {
    anyhow!(
        "Agent service request failed{}. Check the connection settings.",
        status.map(|s| format!(" ({s})")).unwrap_or_default()
    )
}
pub fn content_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|b| b["text"].as_str()).collect(),
        _ => String::new(),
    }
}
pub fn wrap_canonical(canonical: Value) -> Value {
    let mut event = json!({"type":canonical["type"],"id":canonical["event_id"]});
    if let Some(text) = canonical["data"]["text"].as_str() {
        event["content"] = json!(text);
    }
    event["canonical"] = canonical;
    event
}
impl DirectAgentRuntime {
    pub fn new(connection: OpenmaConnection) -> Result<Self> {
        let cursor = if connection.provider.as_deref() == Some("cursor-cloud") {
            Some(CursorCloudRuntime::new(connection.clone())?)
        } else {
            None
        };
        Ok(Self {
            connection,
            client: reqwest::Client::new(),
            on_unauthorized: None,
            managed: Arc::new(Mutex::new(ManagedState::default())),
            cursor,
            clock: Arc::new(current_time),
        })
    }
    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> String + Send + Sync>) -> Self {
        self.clock = clock.clone();
        if let Some(cursor) = self.cursor.take() {
            self.cursor = Some(cursor.with_clock(clock));
        }
        self
    }
    pub fn on_unauthorized(mut self, notify: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.on_unauthorized = Some(notify.clone());
        if let Some(cursor) = self.cursor.take() {
            self.cursor = Some(cursor.on_unauthorized(notify));
        }
        self
    }
    pub fn connection(&self) -> &OpenmaConnection {
        &self.connection
    }
    fn claude(&self) -> bool {
        self.connection.provider.as_deref() == Some("claude-managed")
    }
    pub(crate) async fn response(
        &self,
        method: Method,
        path: &str,
        query: &[(String, String)],
        body: Option<&Value>,
        key: Option<&str>,
        stream: bool,
    ) -> Result<Response> {
        let mut request = self
            .client
            .request(
                method,
                format!("{}{}", self.connection.base_url.trim_end_matches('/'), path),
            )
            .query(query);
        if self.claude() {
            request = request
                .header("x-api-key", &self.connection.api_key)
                .header("anthropic-version", "2023-06-01")
                .header(
                    "anthropic-beta",
                    if path.starts_with("/v1/files/") {
                        "files-api-2025-04-14"
                    } else {
                        "managed-agents-2026-04-01"
                    },
                );
        } else {
            request = request
                .bearer_auth(&self.connection.api_key)
                .header("OpenAI-Beta", "agents=v1");
            if stream {
                request = request.header("Accept", "text/event-stream");
            }
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        if let Some(key) = key {
            request = request.header("Idempotency-Key", key);
        }
        let response = tokio::time::timeout(Duration::from_secs(30), request.send())
            .await
            .map_err(|_| error(None))?
            .map_err(|_| error(None))?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            if status == 401 {
                if let Some(notify) = &self.on_unauthorized {
                    notify();
                }
            }
            return Err(error(Some(status)));
        }
        Ok(response)
    }
    async fn json(
        &self,
        method: Method,
        path: &str,
        query: &[(String, String)],
        body: Option<&Value>,
    ) -> Result<Value> {
        let response = self
            .response(method, path, query, body, None, false)
            .await?;
        let bytes = tokio::time::timeout(Duration::from_secs(30), response.bytes())
            .await
            .map_err(|_| error(None))?
            .map_err(|_| error(None))?;
        if bytes.is_empty() {
            Ok(Value::Null)
        } else {
            serde_json::from_slice(&bytes).map_err(|_| error(None))
        }
    }
    pub(crate) async fn pages(&self, path: &str, query: &[(String, String)]) -> Result<Vec<Value>> {
        let mut all = vec![];
        let mut q = query.to_vec();
        loop {
            let page = self.json(Method::GET, path, &q, None).await?;
            let data = page["data"].as_array().cloned().unwrap_or_default();
            let cursor = if self.claude() {
                page["next_page"].as_str()
            } else if page["has_more"] == true {
                data.last().and_then(|r| r["id"].as_str())
            } else {
                None
            };
            let cursor = cursor.map(str::to_owned);
            all.extend(data);
            let Some(cursor) = cursor else { return Ok(all) };
            let key = if self.claude() { "page" } else { "after" };
            q.retain(|(k, _)| k != key);
            q.push((key.into(), cursor));
        }
    }
    pub async fn catalog(&self) -> Result<Value> {
        if let Some(cursor) = &self.cursor {
            return cursor.catalog().await;
        }
        let agents = self
            .pages(
                if self.claude() {
                    "/v1/agents?beta=true"
                } else {
                    "/agents"
                },
                &[],
            )
            .await?;
        let agents:Vec<Value>=agents.iter().map(|a|json!({"id":a["id"],"name":a["name"].as_str().filter(|s|!s.is_empty()).unwrap_or(a["id"].as_str().unwrap_or(""))})).collect();
        let environments = if self.claude() {
            self.pages("/v1/environments?beta=true",&[]).await?.into_iter().filter(|e|e["config"]["type"]=="cloud"&&e["archived_at"].as_str().is_none_or(str::is_empty)).map(|e|json!({"id":e["id"],"name":e["name"].as_str().filter(|s|!s.is_empty()).unwrap_or(e["id"].as_str().unwrap_or("")),"type":"cloud","runtimeId":null})).collect::<Vec<_>>()
        } else {
            vec![
                json!({"id":"none","name":"No sandbox","type":"cloud","runtimeId":null}),
                json!({"id":"openai_hosted","name":"Hosted sandbox","type":"cloud","runtimeId":null}),
            ]
        };
        Ok(json!({"runners":[],"cloudAgents":agents,"environments":environments}))
    }
    fn session(&self, s: Value) -> Result<Value> {
        if self.claude() {
            return Ok(s);
        }
        let iso = |k: &str| -> Result<String> {
            Ok(DateTime::from_timestamp_millis(
                (s[k].as_f64().context("Invalid agent session timestamp")? * 1000.) as i64,
            )
            .context("Invalid agent session timestamp")?
            .to_rfc3339_opts(SecondsFormat::Millis, true))
        };
        let mut remote = json!({"id":s["id"],"agent":{"id":s["agent"]["id"],"name":s["agent"]["name"].as_str().unwrap_or(s["agent"]["id"].as_str().unwrap_or(""))},"environment_id":s["metadata"]["backchat.environment"].as_str().unwrap_or(s["environment"]["type"].as_str().unwrap_or("")),"title":s["metadata"]["backchat.title"].as_str().unwrap_or(s["id"].as_str().unwrap_or("")),"status":match s["status"].as_str(){Some("in_progress"|"requires_action")=>"running",Some("failed")=>"terminated",_=>"idle"},"created_at":iso("created_at")?,"updated_at":iso("last_active_at")?});
        if let Some(m) = s.get("metadata") {
            remote["metadata"] = m.clone();
        }
        Ok(remote)
    }
    pub async fn create_remote_session(&self, input: &Value) -> Result<Value> {
        if let Some(cursor) = &self.cursor {
            return cursor.create_remote_session(input);
        }
        let body = if self.claude() {
            let mut b = json!({"agent":input["agentId"],"environment_id":input["environmentId"]});
            for k in ["title", "metadata"] {
                if let Some(v) = input.get(k) {
                    b[k] = v.clone();
                }
            }
            b
        } else {
            let mut metadata = input["metadata"].as_object().cloned().unwrap_or_default();
            metadata.insert(
                "backchat.title".into(),
                json!(input["title"].as_str().unwrap_or("")),
            );
            metadata.insert(
                "backchat.environment".into(),
                input["environmentId"].clone(),
            );
            json!({"agent_id":input["agentId"],"environment":{"type":if input["environmentId"]=="none"{"none"}else{"openai_hosted"}},"metadata":metadata})
        };
        self.session(
            self.json(
                Method::POST,
                if self.claude() {
                    "/v1/sessions?beta=true"
                } else {
                    "/agents/sessions"
                },
                &[],
                Some(&body),
            )
            .await?,
        )
    }
    pub async fn list_sessions(&self) -> Result<Vec<Value>> {
        if let Some(cursor) = &self.cursor {
            return cursor.list_sessions().await;
        }
        self.pages(
            if self.claude() {
                "/v1/sessions?beta=true"
            } else {
                "/agents/sessions"
            },
            &[],
        )
        .await?
        .into_iter()
        .map(|s| self.session(s))
        .collect()
    }
    fn session_path(&self, id: &str) -> String {
        if self.claude() {
            format!("/v1/sessions/{}?beta=true", segment(id))
        } else {
            format!("/agents/sessions/{}", segment(id))
        }
    }
    pub async fn retrieve_session(&self, id: &str) -> Result<Value> {
        if let Some(cursor) = &self.cursor {
            return cursor.retrieve_session(id).await;
        }
        self.session(
            self.json(Method::GET, &self.session_path(id), &[], None)
                .await?,
        )
    }
    pub async fn update_session(&self, id: &str, title: &str) -> Result<Value> {
        if let Some(cursor) = &self.cursor {
            return cursor.update_session(id, title).await;
        }
        let body = if self.claude() {
            json!({"title":title})
        } else {
            let s = self
                .json(Method::GET, &self.session_path(id), &[], None)
                .await?;
            let mut m = s["metadata"].as_object().cloned().unwrap_or_default();
            m.insert("backchat.title".into(), json!(title));
            json!({"metadata":m})
        };
        self.session(
            self.json(Method::POST, &self.session_path(id), &[], Some(&body))
                .await?,
        )
    }
    pub async fn send_event(&self, id: &str, event: &Value, key: Option<&str>) -> Result<Value> {
        if let Some(cursor) = &self.cursor {
            return cursor.send_event(id, event).await;
        }
        if self.claude() {
            let mut input = event.as_object().cloned().context("Invalid input event")?;
            input.shift_remove("metadata");
            self.response(
                Method::POST,
                &format!("/v1/sessions/{}/events?beta=true", segment(id)),
                &[],
                Some(&json!({"events":[input]})),
                None,
                false,
            )
            .await?;
            return Ok(Value::Null);
        }
        let operation = key.or_else(|| event["metadata"]["backchat.operation_id"].as_str());
        let input = match event["type"].as_str() {
            Some("user.message") => {
                json!({"type":"agent.session.input.message","input":[{"role":"user","content":[{"type":"input_text","text":content_text(&event["content"])}]}]})
            }
            Some("user.interrupt") => json!({"type":"agent.session.input.cancel"}),
            Some("user.custom_tool_result") => {
                let s = self
                    .json(Method::GET, &self.session_path(id), &[], None)
                    .await?;
                let pending = s["required_actions"]
                    .as_array()
                    .and_then(|a| {
                        a.iter().find(|a| {
                            a["type"] == "function_call"
                                && a["call_id"] == event["custom_tool_use_id"]
                        })
                    })
                    .ok_or_else(|| error(None))?;
                let failed = event["is_error"] == true;
                let mut input = json!({"type":"agent.session.input.tool_result","call_id":pending["call_id"],"turn_id":pending["turn_id"],"success":!failed});
                input[if failed { "error" } else { "output" }] =
                    json!(content_text(&event["content"]));
                input
            }
            _ => return Err(error(None)),
        };
        self.response(
            Method::POST,
            &format!("/agents/sessions/{}/events", segment(id)),
            &[],
            Some(&json!({"events":[input]})),
            operation,
            false,
        )
        .await?;
        Ok(Value::Null)
    }
    fn context(&self, id: &str) -> Value {
        json!({"sessionId":id,"now":(self.clock)()})
    }
    fn managed_event(&self, id: &str, wire: &Value) -> Result<Vec<Value>> {
        let mut state = self.managed.lock().unwrap();
        if wire["type"] == "user.message" {
            state.turn_id = wire["id"].as_str().map(str::to_owned);
        }
        let mut context = json!({"sessionId":id,"ingestedAt":wire["processed_at"].as_str().or_else(||wire["created_at"].as_str()).map(str::to_owned).unwrap_or_else(||(self.clock)())});
        if let Some(turn) = &state.turn_id {
            context["turnId"] = json!(turn);
        }
        if wire["type"] == "event_delta" {
            state.stream_index += 1;
            context["seq"] = json!(state.stream_index);
        }
        let mut canonical = protocol::decode_managed_stream_event(wire, &context)?["event"].take();
        canonical
            .as_object_mut()
            .context("Invalid canonical event")?
            .shift_remove("seq");
        let mut event = wrap_canonical(canonical);
        event["wire"] = wire.clone();
        let mut events = vec![event];
        if let Some(turn) = &state.turn_id {
            if matches!(
                wire["type"].as_str(),
                Some("session.status_idle" | "session.status_terminated")
            ) && wire["stop_reason"]["type"] != "requires_action"
            {
                let mut data = json!({});
                if let Some(reason) = wire["stop_reason"].get("type") {
                    data["stop_reason"] = reason.clone();
                }
                events.push(wrap_canonical(protocol::create_openma_event(&json!({"event_id":format!("{}:turn",wire["id"].as_str().unwrap_or("undefined")),"session_id":id,"turn_id":turn,"source":{"kind":"harness","harness":self.connection.provider},"occurred_at":(self.clock)(),"type":if wire["type"]=="session.status_terminated"{"turn.cancelled"}else{"turn.completed"},"data":data}))?));
            }
        }
        Ok(events)
    }
    fn pending(&self, id: &str, event_id: &str, session: &Value) -> Result<Value> {
        let mut context = self.context(id);
        context["eventId"] = json!(event_id);
        let decoded = protocol::decode_openai_agents_pending_actions(session, &context)?;
        let mut event = wrap_canonical(decoded["event"].clone());
        event["pendingActions"]=json!(decoded["functionCalls"].as_array().into_iter().flatten().map(|a|json!({"id":a["call_id"],"type":"custom_result","event":{"type":"function_call","id":a["call_id"],"name":a["name"],"input":a["arguments"],"turn_id":a["turn_id"]}})).collect::<Vec<_>>());
        Ok(event)
    }
    fn openai_event(&self, id: &str, wire: &Value) -> Result<Vec<Value>> {
        protocol::decode_openai_agents_stream_event(wire, &self.context(id))?
            .into_iter()
            .map(|e| {
                if !wire["session"].is_null() && e["type"] == "vendor.event" {
                    self.pending(
                        id,
                        &format!(
                            "{}:required",
                            wire["event_id"].as_str().unwrap_or("undefined")
                        ),
                        &wire["session"],
                    )
                } else {
                    Ok(wrap_canonical(e))
                }
            })
            .collect()
    }
    pub async fn history(&self, id: &str, prefer_local: bool) -> Result<Vec<Value>> {
        if let Some(cursor) = &self.cursor {
            return cursor.history(id, prefer_local).await;
        }
        if self.claude() {
            self.managed.lock().unwrap().turn_id = None;
            let rows = self
                .pages(
                    &format!("/v1/sessions/{}/events?beta=true", segment(id)),
                    &[("order".into(), "asc".into())],
                )
                .await?;
            let mut events = vec![];
            for row in rows {
                events.extend(self.managed_event(id, &row)?);
            }
            return Ok(events);
        }
        let items_path = format!("/agents/sessions/{}/items", segment(id));
        let turns_path = format!("/agents/sessions/{}/turns", segment(id));
        let query = [("order".into(), "asc".into())];
        let (items, turns) = tokio::try_join!(
            self.pages(&items_path, &query),
            self.pages(&turns_path, &query)
        )?;
        let mut events = vec![];
        for item in items {
            events.push(wrap_canonical(protocol::decode_openai_agents_item(
                &item,
                &self.context(id),
            )?));
        }
        for turn in turns {
            if turn["subagent_id"].is_null() {
                events.push(wrap_canonical(protocol::decode_openai_agents_turn(
                    &turn,
                    &self.context(id),
                )?));
            }
        }
        let session = self
            .json(Method::GET, &self.session_path(id), &[], None)
            .await?;
        events.push(self.pending(id, &format!("required:{}", uuid::Uuid::new_v4()), &session)?);
        Ok(events)
    }
    pub async fn stream<F, C>(
        &self,
        id: &str,
        cancelled: Option<watch::Receiver<bool>>,
        connected: C,
        mut emit: F,
    ) -> Result<()>
    where
        F: FnMut(Value),
        C: FnOnce(),
    {
        if let Some(cursor) = &self.cursor {
            return cursor.stream(id, cancelled, connected, emit).await;
        }
        let work = async {
            let path = if self.claude() {
                format!("/v1/sessions/{}/events/stream?beta=true", segment(id))
            } else {
                format!("/agents/sessions/{}/events", segment(id))
            };
            let query = if self.claude() {
                vec![("event_deltas[]".into(), "agent.message".into())]
            } else {
                vec![]
            };
            let response = self
                .response(Method::GET, &path, &query, None, None, true)
                .await?;
            connected();
            let mut stream = response.bytes_stream();
            let mut decoder = SseDecoder::default();
            while let Some(bytes) = stream.next().await {
                for frame in decoder.push(&bytes.map_err(|_| error(None))?, false)? {
                    if frame.data == "[DONE]" {
                        return Ok(());
                    }
                    if frame.event == "ping" {
                        continue;
                    }
                    if frame.event == "error" {
                        return Err(error(None));
                    }
                    if self.claude() && !CLAUDE_STREAM_EVENTS.contains(&frame.event.as_str()) {
                        continue;
                    }
                    let wire: Value = serde_json::from_str(&frame.data).map_err(|_| error(None))?;
                    let events = if self.claude() {
                        self.managed_event(id, &wire)?
                    } else {
                        self.openai_event(id, &wire)?
                    };
                    for event in events {
                        emit(event);
                    }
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
}

const CLAUDE_STREAM_EVENTS: &[&str] = &[
    "completion",
    "message_start",
    "message_delta",
    "message_stop",
    "content_block_start",
    "content_block_delta",
    "content_block_stop",
    "message",
    "user.message",
    "user.interrupt",
    "user.tool_confirmation",
    "user.custom_tool_result",
    "user.tool_result",
    "agent.message",
    "agent.thinking",
    "agent.tool_use",
    "agent.tool_result",
    "agent.mcp_tool_use",
    "agent.mcp_tool_result",
    "agent.custom_tool_use",
    "agent.thread_context_compacted",
    "session.status_running",
    "session.status_idle",
    "session.status_rescheduled",
    "session.status_terminated",
    "session.error",
    "session.deleted",
    "session.updated",
    "span.model_request_start",
    "span.model_request_end",
    "span.outcome_evaluation_start",
    "span.outcome_evaluation_ongoing",
    "span.outcome_evaluation_end",
    "user.define_outcome",
    "agent.thread_message_received",
    "agent.thread_message_sent",
    "agent.session_thread_message_received",
    "agent.session_thread_message_sent",
    "session.thread_created",
    "session.thread_status_created",
    "session.thread_status_running",
    "session.thread_status_idle",
    "session.thread_status_rescheduled",
    "session.thread_status_terminated",
    "event_start",
    "event_delta",
    "system.message",
    "ping",
    "error",
];
