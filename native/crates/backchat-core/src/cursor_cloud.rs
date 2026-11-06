//! Cursor Cloud's delayed creation, history fallback and resumable run follower.
use crate::{
    cursor_client::*,
    direct_runtime::{content_text, wrap_canonical},
    openma_account::OpenmaConnection,
    protocol,
};
use anyhow::{Result, anyhow};
use chrono::{SecondsFormat, Utc};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc, time::Duration};
use tokio::sync::watch;
fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
fn terminal(status: &str) -> bool {
    matches!(status, "FINISHED" | "ERROR" | "CANCELLED" | "EXPIRED")
}
fn str_field<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
pub fn cursor_remote_status(agent: &Value, run: Option<&str>) -> &'static str {
    if agent["status"] == "ARCHIVED" {
        "terminated"
    } else if agent["status"] == "IDLE" || run.is_some_and(terminal) {
        "idle"
    } else if agent["status"] == "ACTIVE" || matches!(run, Some("CREATING" | "RUNNING")) {
        "running"
    } else {
        "idle"
    }
}
pub fn to_remote_session(agent: &Value, run: Option<&str>, title: Option<&str>) -> Value {
    let repo = agent["repos"].as_array().and_then(|a| {
        a.iter()
            .find(|r| r["url"].as_str().is_some_and(|s| !s.is_empty()))
    });
    let mut metadata = json!({});
    for (key, value) in [
        ("backchat.cursor.url", agent["url"].as_str()),
        ("backchat.cursor.repo", repo.and_then(|r| r["url"].as_str())),
        (
            "backchat.cursor.branch",
            repo.and_then(|r| r["startingRef"].as_str()),
        ),
        ("backchat.cursor.run", agent["latestRunId"].as_str()),
    ] {
        if let Some(value) = value.filter(|s| !s.is_empty()) {
            metadata[key] = json!(value);
        }
    }
    json!({"id":agent["id"],"agent":{"id":"cursor-cloud","name":agent["name"].as_str().filter(|s|!s.is_empty()).unwrap_or("Cursor Cloud")},"environment_id":agent["env"]["type"].as_str().filter(|s|!s.is_empty()).unwrap_or("cloud"),"title":title.or_else(||agent["name"].as_str()).unwrap_or(str_field(agent,"id")),"status":cursor_remote_status(agent,run),"created_at":agent["createdAt"],"updated_at":agent["updatedAt"],"metadata":metadata})
}
fn placeholder(id: &str, title: &str, binding: Option<&Value>, time: String) -> Value {
    let mut metadata = json!({"backchat.cursor.pending":"1"});
    if let Some(binding) = binding {
        for (key, field) in [
            ("backchat.cursor.repo", "repoUrl"),
            ("backchat.cursor.branch", "startingRef"),
        ] {
            if let Some(v) = binding[field].as_str().filter(|s| !s.is_empty()) {
                metadata[key] = json!(v);
            }
        }
    }
    json!({"id":id,"agent":{"id":"cursor-cloud","name":"Cursor Cloud"},"environment_id":"cloud","title":title,"status":"idle","created_at":time,"updated_at":time,"metadata":metadata})
}
#[derive(Clone)]
pub struct CursorCloudRuntime {
    pub client: CursorCloudClient,
    clock: Arc<dyn Fn() -> String + Send + Sync>,
}
impl CursorCloudRuntime {
    pub fn new(connection: OpenmaConnection) -> Result<Self> {
        Ok(Self {
            client: CursorCloudClient::new(connection),
            clock: Arc::new(now),
        })
    }
    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> String + Send + Sync>) -> Self {
        self.clock = clock;
        self
    }
    pub fn on_unauthorized(mut self, notify: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.client = self.client.on_unauthorized(notify);
        self
    }
    pub async fn catalog(&self) -> Result<Value> {
        let models = self.client.list_models().await?;
        let repos = match self.client.list_repositories(1500).await {
            Ok(r) => r,
            Err(e)
                if e.downcast_ref::<CursorRequestError>()
                    .is_some_and(|e| e.status == Some(401)) =>
            {
                return Err(e);
            }
            Err(_) => vec![],
        };
        let mut agents = vec![json!({"id":"default","name":"Default"})];
        agents.extend(models.into_iter().filter(|m| m["id"] != "default"));
        let mut catalog = json!({"runners":[],"cloudAgents":agents,"environments":[{"id":"cloud","name":"Cursor Cloud","type":"cloud","runtimeId":null}]});
        if !repos.is_empty() {
            catalog["repositories"] = json!(repos);
        }
        Ok(catalog)
    }
    pub fn create_remote_session(&self, input: &Value) -> Result<Value> {
        Ok(placeholder(
            &format!("bc-{}", uuid::Uuid::new_v4()),
            str_field(input, "title"),
            input.get("cursor"),
            (self.clock)(),
        ))
    }
    pub async fn list_sessions(&self) -> Result<Vec<Value>> {
        Ok(self
            .client
            .list_agents()
            .await?
            .iter()
            .map(|a| to_remote_session(a, None, None))
            .collect())
    }
    pub async fn retrieve_session(&self, id: &str) -> Result<Value> {
        let Some(agent) = self.client.get_agent(id).await? else {
            return Ok(placeholder(id, id, None, (self.clock)()));
        };
        let run = if agent["latestRunId"].as_str().is_some_and(|s| !s.is_empty())
            && !matches!(agent["status"].as_str(), Some("ARCHIVED" | "IDLE"))
        {
            Some(
                self.client
                    .get_run(id, str_field(&agent, "latestRunId"))
                    .await?,
            )
        } else {
            None
        };
        Ok(to_remote_session(
            &agent,
            run.as_ref().and_then(|r| r["status"].as_str()),
            None,
        ))
    }
    pub async fn update_session(&self, id: &str, title: &str) -> Result<Value> {
        let mut session = self.retrieve_session(id).await?;
        session["title"] = json!(title);
        Ok(session)
    }
    pub async fn send_event(&self, id: &str, event: &Value) -> Result<Value> {
        match event["type"].as_str() {
            Some("user.custom_tool_result") => {
                return Err(CursorRequestError::new(
                    Some(400),
                    Some("validation_error"),
                    "Cursor Cloud Agents do not accept client tool results",
                )
                .into());
            }
            Some("user.interrupt") => {
                let agent = self.client.get_agent(id).await?;
                let run = agent
                    .as_ref()
                    .and_then(|a| a["latestRunId"].as_str())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        CursorRequestError::new(
                            Some(409),
                            Some("run_not_cancellable"),
                            "Cursor Cloud request failed (409 run_not_cancellable)",
                        )
                    })?;
                self.client.cancel_run(id, run).await?;
                return Ok(json!({"runId":run}));
            }
            Some("user.message") => {}
            _ => {
                return Err(CursorRequestError::new(
                    Some(400),
                    Some("validation_error"),
                    "Unsupported input event",
                )
                .into());
            }
        };
        let prompt = content_text(&event["content"]).trim().to_owned();
        if prompt.is_empty() {
            return Err(CursorRequestError::new(
                Some(400),
                Some("validation_error"),
                "Enter a message",
            )
            .into());
        }
        let metadata = &event["metadata"];
        let repo = str_field(metadata, "backchat.cursor.repo").trim();
        let branch = str_field(metadata, "backchat.cursor.branch").trim();
        let model = str_field(metadata, "backchat.cursor.model").trim();
        let title = str_field(metadata, "backchat.cursor.title").trim();
        let repository = if repo.is_empty() {
            None
        } else {
            Some(cursor_repository_url(repo).ok_or_else(|| {
                CursorRequestError::new(
                    Some(400),
                    Some("validation_error"),
                    "Enter a repository URL such as https://github.com/org/repo",
                )
            })?)
        };
        let existing = self.client.get_agent(id).await?;
        if existing.is_none() {
            let mut body = json!({"agentId":id,"prompt":{"text":prompt}});
            if !title.is_empty() {
                body["name"] = json!(String::from_utf16_lossy(
                    &title.encode_utf16().take(100).collect::<Vec<_>>()
                ));
            }
            if !model.is_empty() && model != "default" {
                body["model"] = json!({"id":model});
            }
            if let Some(repo) = repository {
                let mut r = json!({"url":repo});
                if !branch.is_empty() {
                    r["startingRef"] = json!(branch);
                }
                body["repos"] = json!([r]);
            }
            match self.client.create_agent(&body).await {
                Ok(created) => return Ok(json!({"runId":created["run"]["id"]})),
                Err(e)
                    if e.downcast_ref::<CursorRequestError>()
                        .is_some_and(|e| e.code.as_deref() == Some("agent_id_conflict")) =>
                {
                    let agent = self.client.get_agent(id).await?;
                    let mut value = json!({});
                    if let Some(run) = agent.as_ref().and_then(|a| a.get("latestRunId")) {
                        value["runId"] = run.clone();
                    }
                    return Ok(value);
                }
                Err(e) => return Err(e),
            }
        }
        if existing.unwrap()["status"] == "ARCHIVED" {
            return Err(CursorRequestError::new(
                Some(409),
                Some("agent_archived"),
                "Cursor Cloud request failed (409 agent_archived)",
            )
            .into());
        }
        let run = self.client.create_run(id, &prompt).await?;
        Ok(json!({"runId":run["id"]}))
    }
    fn decode(&self, id: &str, turn: &str, event: &Value) -> Result<Vec<Value>> {
        Ok(protocol::decode_cursor_cloud_run_stream_event(
            event,
            &json!({"sessionId":id,"turnId":turn,"now":(self.clock)()}),
        )?
        .into_iter()
        .map(wrap_canonical)
        .collect())
    }
    pub async fn history(&self, id: &str, prefer_local: bool) -> Result<Vec<Value>> {
        if prefer_local {
            return Ok(vec![]);
        }
        let work = async {
            let mut events = vec![];
            if let Some(messages) = self
                .client
                .conversation(id)
                .await?
                .filter(|m| !m.is_empty())
            {
                let mut turn = 0;
                for (index, message) in messages.iter().enumerate() {
                    if message["type"] == "user_message" {
                        turn = index;
                    }
                    if let Some(sse) = conversation_event(index, message) {
                        events.extend(self.decode(id, &format!("v0:{turn}"), &sse)?);
                    }
                }
                return Ok::<Vec<Value>, anyhow::Error>(events);
            }
            let mut runs = self.client.list_runs(id).await?;
            runs.reverse();
            for run in runs {
                events.extend(self.decode(id, str_field(&run, "id"), &run_event(&run))?);
            }
            Ok(events)
        };
        match work.await {
            Err(e)
                if e.downcast_ref::<CursorRequestError>()
                    .is_some_and(|e| e.status == Some(404)) =>
            {
                Ok(vec![])
            }
            r => r,
        }
    }
    fn emit<F: FnMut(Value)>(
        &self,
        id: &str,
        turn: &str,
        sse: &Value,
        seen: &mut HashSet<String>,
        emit: &mut F,
    ) -> Result<()> {
        for event in self.decode(id, turn, sse)? {
            if let Some(id) = event["id"].as_str().filter(|s| !s.is_empty()) {
                if seen.insert(id.into()) {
                    emit(event);
                }
            }
        }
        Ok(())
    }
    async fn terminal_run<F: FnMut(Value)>(
        &self,
        id: &str,
        run: &str,
        seen: &mut HashSet<String>,
        emit: &mut F,
    ) -> Result<()> {
        loop {
            let value = self.client.get_run(id, run).await?;
            if terminal(str_field(&value, "status")) {
                return self.emit(id, run, &run_event(&value), seen, emit);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    async fn wait_for_next_run(&self, id: &str, run: &str) -> Result<()> {
        let mut wait = 1000;
        loop {
            let agent = self.client.get_agent(id).await?;
            if agent
                .as_ref()
                .and_then(|a| a["latestRunId"].as_str())
                .is_some_and(|r| !r.is_empty() && r != run)
            {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(wait)).await;
            wait = (wait + 1000).min(5000);
        }
    }
    async fn follow<F: FnMut(Value)>(
        &self,
        id: &str,
        mut emit: F,
        cancelled: Option<&watch::Receiver<bool>>,
    ) -> Result<()> {
        let mut last_event_id: Option<String> = None;
        let mut run_id = String::new();
        let mut seen = HashSet::new();
        let mut backoff = 250;
        loop {
            if cancelled.is_some_and(|c| *c.borrow()) {
                return Ok(());
            }
            let agent = self.client.get_agent(id).await?;
            let next_run = agent
                .as_ref()
                .and_then(|a| a["latestRunId"].as_str())
                .filter(|s| !s.is_empty());
            let Some(next_run) = next_run else {
                tokio::time::sleep(Duration::from_millis(400)).await;
                continue;
            };
            if next_run != run_id {
                run_id = next_run.into();
                last_event_id = None;
            }
            let response = self
                .client
                .open_run_stream(id, &run_id, last_event_id.as_deref())
                .await?;
            let status = response.status().as_u16();
            if status == 410 {
                drop(response);
                self.terminal_run(id, &run_id, &mut seen, &mut emit).await?;
                if cancelled.is_some_and(|c| *c.borrow()) {
                    return Ok(());
                }
                self.wait_for_next_run(id, &run_id).await?;
                backoff = 250;
                continue;
            }
            if !response.status().is_success() {
                drop(response);
                if status == 401 {
                    return Err(CursorRequestError::new(
                        Some(401),
                        Some("unauthorized"),
                        "Cursor Cloud request failed (401 unauthorized)",
                    )
                    .into());
                }
                if status == 404 {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    continue;
                }
                tokio::time::sleep(Duration::from_millis(backoff)).await;
                backoff = (backoff * 2).min(8000);
                continue;
            }
            backoff = 250;
            let mut stream = response.bytes_stream();
            let mut decoder = CursorSseDecoder::default();
            let mut saw_done = false;
            let mut dropped = false;
            loop {
                let chunk = stream.next().await;
                let (bytes, eof) = match chunk {
                    Some(Ok(bytes)) => (bytes.to_vec(), false),
                    Some(Err(_)) => {
                        dropped = true;
                        break;
                    }
                    None => (vec![], true),
                };
                for sse in decoder.push(&bytes, eof) {
                    if let Some(id) = sse["id"].as_str() {
                        last_event_id = Some(id.into());
                    }
                    self.emit(id, &run_id, &sse, &mut seen, &mut emit)?;
                    if cancelled.is_some_and(|c| *c.borrow()) {
                        return Ok(());
                    }
                    if sse["event"] == "error" && sse["data"]["code"] == "stream_unavailable" {
                        dropped = true;
                        break;
                    }
                    if sse["event"] == "done" {
                        saw_done = true;
                        break;
                    }
                }
                if eof || dropped || saw_done {
                    break;
                }
            }
            drop(stream);
            if dropped || !saw_done {
                tokio::time::sleep(Duration::from_millis(backoff)).await;
                backoff = (backoff * 2).min(8000);
                continue;
            }
            self.wait_for_next_run(id, &run_id).await?;
        }
    }
    pub async fn stream<F, C>(
        &self,
        id: &str,
        cancelled: Option<watch::Receiver<bool>>,
        connected: C,
        emit: F,
    ) -> Result<()>
    where
        F: FnMut(Value),
        C: FnOnce(),
    {
        let observed = cancelled.clone();
        let work = async {
            self.client.get_agent(id).await?;
            connected();
            self.follow(id, emit, observed.as_ref()).await
        };
        if let Some(mut cancelled) = cancelled {
            if *cancelled.borrow() {
                return Ok(());
            }
            tokio::select! {r=work=>r,_=async{while !*cancelled.borrow(){if cancelled.changed().await.is_err(){std::future::pending::<()>().await;}}}=>Ok(())}
        } else {
            work.await
        }
    }
}
pub fn conversation_event(index: usize, message: &Value) -> Option<Value> {
    let id = format!("v0:{index}:{}", str_field(message, "type"));
    match message["type"].as_str() {
        Some("user_message") => Some(
            json!({"event":"interaction_update","id":id,"data":{"type":"user-message-appended","userMessage":{"type":"user_message","text":str_field(message,"text")}}}),
        ),
        Some("assistant_message") => {
            Some(json!({"event":"assistant","id":id,"data":{"text":str_field(message,"text")}}))
        }
        _ => None,
    }
}
pub fn run_event(run: &Value) -> Value {
    if terminal(str_field(run, "status")) {
        let mut data = json!({"runId":run["id"],"status":run["status"]});
        for (src, dst) in [
            ("result", "text"),
            ("durationMs", "durationMs"),
            ("git", "git"),
        ] {
            if let Some(v) = run.get(src) {
                data[dst] = v.clone();
            }
        }
        json!({"event":"result","id":format!("run:{}",str_field(run,"id")),"data":data})
    } else {
        json!({"event":"status","data":{"runId":run["id"],"status":run["status"].as_str().filter(|s|!s.is_empty()).unwrap_or("CREATING")}})
    }
}
/// Resolve the original project-folder defaults without changing the chosen repository.
pub async fn resolve_cursor_binding(binding: &Value) -> Result<Value> {
    let mut next = if binding.is_object() {
        binding.clone()
    } else {
        json!({})
    };
    if next["repoUrl"] == "" {
        let mut out = json!({});
        if let Some(path) = next.get("sourcePath") {
            out["sourcePath"] = path.clone();
        }
        if let Some(branch) = next["startingRef"].as_str().filter(|s| !s.is_empty()) {
            out["startingRef"] = json!(branch);
        }
        return Ok(out);
    }
    if let Some(repo) = next["repoUrl"].as_str().filter(|s| !s.trim().is_empty()) {
        next["repoUrl"] = json!(cursor_repository_url(repo).ok_or_else(|| anyhow!(
            "Enter a repository URL such as https://github.com/org/repo"
        ))?);
    }
    let source = next["sourcePath"].as_str().map(str::to_owned);
    if let Some(source) = source {
        let valid = tokio::process::Command::new("git")
            .args(["-C", &source, "rev-parse", "HEAD"])
            .output()
            .await
            .is_ok_and(|o| o.status.success());
        if valid {
            if next["repoUrl"].as_str().is_none_or(|s| s.trim().is_empty()) {
                if let Ok(out) = tokio::process::Command::new("git")
                    .args(["-C", &source, "remote", "get-url", "origin"])
                    .output()
                    .await
                {
                    if out.status.success() {
                        if let Some(repo) =
                            cursor_repository_url(String::from_utf8_lossy(&out.stdout).trim())
                        {
                            next["repoUrl"] = json!(repo);
                        }
                    }
                }
            }
            if next["startingRef"].as_str().is_none_or(str::is_empty) {
                if let Ok(out) = tokio::process::Command::new("git")
                    .args(["-C", &source, "rev-parse", "--abbrev-ref", "HEAD"])
                    .output()
                    .await
                {
                    let branch = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                    if out.status.success() && branch != "HEAD" && !branch.is_empty() {
                        next["startingRef"] = json!(branch);
                    }
                }
            }
        }
    }
    Ok(next)
}
