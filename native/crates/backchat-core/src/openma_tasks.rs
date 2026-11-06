//! Durable, account-scoped remote tasks and owned subscriptions.
//! Stream-before-history ordering, uncertain sends and Cursor's local queue follow openma-tasks.ts.
use crate::{
    cursor_client::CursorRequestError,
    cursor_cloud::resolve_cursor_binding,
    direct_runtime::DirectAgentRuntime,
    openma_account::{OpenmaAccount, OpenmaConnection},
    openma_actions::pending_actions,
    openma_cloud::{OpenmaCloud, OpenmaRequestError},
    openma_store::{OpenmaScope, OpenmaTaskStore, PreferencesPatch, desktop_task_id},
};
use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    path::Path,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
fn stamp(value: &Value, fallback: i64) -> i64 {
    value
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.timestamp_millis())
        .unwrap_or(fallback)
}
fn now() -> i64 {
    Utc::now().timestamp_millis()
}
fn string<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}
fn scope(v: &Value) -> Result<OpenmaScope> {
    Ok(serde_json::from_value(v.clone())?)
}
pub fn input_identity_prefix(workspace: &str, session: &str, key: &str) -> String {
    format!(
        "sevt_req_{:x}_",
        Sha256::digest(json!([workspace, session, key]).to_string().as_bytes())
    )
}
#[derive(Clone)]
pub enum RemoteClient {
    Cloud(OpenmaCloud),
    Direct(DirectAgentRuntime),
}
impl RemoteClient {
    pub async fn catalog(&self) -> Result<Value> {
        match self {
            Self::Cloud(c) => c.catalog(None).await,
            Self::Direct(c) => c.catalog().await,
        }
    }
    pub async fn list_sessions(&self) -> Result<Vec<Value>> {
        match self {
            Self::Cloud(c) => c.list_sessions().await,
            Self::Direct(c) => c.list_sessions().await,
        }
    }
    pub async fn retrieve_session(&self, id: &str) -> Result<Value> {
        match self {
            Self::Cloud(c) => c.retrieve_session(id).await,
            Self::Direct(c) => c.retrieve_session(id).await,
        }
    }
    pub async fn update_session(&self, id: &str, title: &str) -> Result<Value> {
        match self {
            Self::Cloud(c) => c.update_session(id, title).await,
            Self::Direct(c) => c.update_session(id, title).await,
        }
    }
    pub async fn create_remote_session(&self, input: &Value) -> Result<Value> {
        match self {
            Self::Cloud(c) => c.create_remote_session(input).await,
            Self::Direct(c) => c.create_remote_session(input).await,
        }
    }
    pub async fn history(&self, id: &str, local: bool) -> Result<Vec<Value>> {
        match self {
            Self::Cloud(c) => c.history(id).await,
            Self::Direct(c) => c.history(id, local).await,
        }
    }
    pub async fn send_event(&self, id: &str, event: &Value, key: Option<&str>) -> Result<Value> {
        match self {
            Self::Cloud(c) => {
                c.send_event(id, event, key).await?;
                Ok(Value::Null)
            }
            Self::Direct(c) => c.send_event(id, event, key).await,
        }
    }
    pub async fn stream<F, C>(
        &self,
        id: &str,
        cancel: watch::Receiver<bool>,
        connected: C,
        emit: F,
    ) -> Result<()>
    where
        F: FnMut(Value),
        C: FnOnce(),
    {
        match self {
            Self::Cloud(c) => c.stream(id, Some(cancel), connected, emit).await,
            Self::Direct(c) => c.stream(id, Some(cancel), connected, emit).await,
        }
    }
}
struct Observer {
    owners: HashSet<String>,
    cancel: watch::Sender<bool>,
    connection: String,
    transient: Vec<Value>,
    error: Option<String>,
    credentials: OpenmaConnection,
    publish_pending: bool,
    generation: String,
}
#[derive(Clone)]
pub enum TaskEvent {
    Snapshot(Value),
    Updated(Value),
}
pub type CatalogLoader =
    Arc<dyn Fn(OpenmaScope) -> Pin<Box<dyn Future<Output = Result<Value>> + Send>> + Send + Sync>;
pub type RunnerPaths = Arc<dyn Fn(&Value) -> Result<Option<Vec<std::path::PathBuf>>> + Send + Sync>;
pub struct TaskOptions {
    pub catalog: Option<CatalogLoader>,
    pub clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    pub reconnect: Duration,
    pub runner_paths: Option<RunnerPaths>,
}
impl Default for TaskOptions {
    fn default() -> Self {
        Self {
            catalog: None,
            clock: Arc::new(now),
            reconnect: Duration::from_secs(1),
            runner_paths: None,
        }
    }
}
pub struct OpenmaTasks {
    pub account: Arc<OpenmaAccount>,
    store: Mutex<OpenmaTaskStore>,
    observers: Mutex<HashMap<String, Observer>>,
    updates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    cursor_sending: Mutex<HashSet<String>>,
    closed: AtomicBool,
    handle: tokio::runtime::Handle,
    events: broadcast::Sender<TaskEvent>,
    reconnect: Duration,
    options: TaskOptions,
}
impl OpenmaTasks {
    pub fn open(
        directory: impl AsRef<Path>,
        account: Arc<OpenmaAccount>,
        handle: tokio::runtime::Handle,
    ) -> Result<Arc<Self>> {
        Self::open_with_options(directory, account, handle, TaskOptions::default())
    }
    pub fn open_with_options(
        directory: impl AsRef<Path>,
        account: Arc<OpenmaAccount>,
        handle: tokio::runtime::Handle,
        options: TaskOptions,
    ) -> Result<Arc<Self>> {
        let (events, _) = broadcast::channel(256);
        let this = Arc::new(Self {
            store: Mutex::new(OpenmaTaskStore::open_with_clock(
                directory.as_ref().join("tasks.db"),
                options.clock.clone(),
            )?),
            account,
            observers: Mutex::new(HashMap::new()),
            updates: Mutex::new(HashMap::new()),
            cursor_sending: Mutex::new(HashSet::new()),
            closed: AtomicBool::new(false),
            handle,
            events,
            reconnect: options.reconnect,
            options,
        });
        let weak = Arc::downgrade(&this);
        let mut changes = this.account.subscribe();
        this.handle.spawn(async move {
            while changes.changed().await.is_ok() {
                let Some(this) = weak.upgrade() else { break };
                if this.closed.load(Ordering::SeqCst) {
                    break;
                }
                let invalid: Vec<String> = this
                    .observers
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(_, o)| this.account.assert_connection(&o.credentials).is_err())
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in invalid {
                    this.stop_observer(&id);
                }
            }
        });
        Ok(this)
    }
    pub async fn catalog(&self, connection: &OpenmaConnection) -> Result<Value> {
        if let Some(load) = &self.options.catalog {
            load(connection.scope()).await
        } else {
            self.client(connection)?.catalog().await
        }
    }
    pub fn subscribe(&self) -> broadcast::Receiver<TaskEvent> {
        self.events.subscribe()
    }
    fn check(&self, c: &OpenmaConnection) -> Result<()> {
        if self.closed.load(Ordering::SeqCst) {
            bail!("OpenMA client is closed")
        };
        self.account.assert_connection(c)
    }
    pub fn client(&self, c: &OpenmaConnection) -> Result<RemoteClient> {
        let account = self.account.clone();
        let connection = c.clone();
        let notify = Arc::new(move || account.invalidate(&connection));
        Ok(if c.provider.is_some() {
            RemoteClient::Direct(DirectAgentRuntime::new(c.clone())?.on_unauthorized(notify))
        } else {
            RemoteClient::Cloud(OpenmaCloud::new(c.clone())?.on_unauthorized(notify))
        })
    }
    pub fn task(&self, id: &str) -> Result<Value> {
        if self.closed.load(Ordering::SeqCst) {
            bail!("OpenMA client is closed")
        };
        let task = self
            .store
            .lock()
            .unwrap()
            .get(id)?
            .context("Unknown OpenMA task")?;
        self.account.connection(Some(&scope(&task)?))?;
        Ok(task)
    }
    pub fn list(&self, requested: Option<&OpenmaScope>) -> Result<Vec<Value>> {
        if self.closed.load(Ordering::SeqCst) {
            bail!("OpenMA client is closed")
        };
        let connections = if let Some(scope) = requested {
            vec![self.account.connection(Some(scope))?]
        } else {
            self.account.connections()
        };
        let store = self.store.lock().unwrap();
        let mut all = vec![];
        for c in connections {
            all.extend(store.list(&c.scope())?);
        }
        Ok(all)
    }
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Value>> {
        if self.closed.load(Ordering::SeqCst) {
            bail!("OpenMA client is closed")
        };
        if query.encode_utf16().count() > 500 || !(1..=100).contains(&limit) {
            bail!("Invalid task search")
        };
        let mut hits = vec![];
        for c in self.account.connections() {
            hits.extend(
                self.store
                    .lock()
                    .unwrap()
                    .search(&c.scope(), query, limit as i64)?,
            );
        }
        hits.sort_by_key(|h| std::cmp::Reverse(h["ts"].as_i64().unwrap_or(0)));
        hits.truncate(limit);
        Ok(hits)
    }
    pub async fn update(self: &Arc<Self>, id: &str, patch: &Value) -> Result<Value> {
        self.task(id)?;
        let p = patch.as_object().context("Invalid OpenMA task update")?;
        if p.is_empty()
            || p.keys()
                .any(|k| !matches!(k.as_str(), "title" | "pinned" | "archived"))
            || p.get("title").is_some_and(|v| {
                v.as_str()
                    .is_none_or(|s| s.trim().is_empty() || s.encode_utf16().count() > 500)
            })
            || ["pinned", "archived"]
                .iter()
                .any(|k| p.get(*k).is_some_and(|v| !v.is_boolean()))
        {
            bail!("Invalid OpenMA task update")
        };
        let lock = self
            .updates
            .lock()
            .unwrap()
            .entry(id.into())
            .or_default()
            .clone();
        let _guard = lock.lock().await;
        let task = self.task(id)?;
        let connection = self.account.connection(Some(&scope(&task)?))?;
        if let Some(title) = patch["title"].as_str() {
            let remote = self
                .client(&connection)?
                .update_session(string(&task, "sessionId"), title.trim())
                .await?;
            self.check(&connection)?;
            let store = self.store.lock().unwrap();
            let mut current = store.get(id)?.context("Unknown OpenMA task")?;
            current["title"] = remote
                .get("title")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or(json!(title.trim()));
            if current["revision"] == task["revision"] {
                current["status"] = remote["status"].clone();
            }
            current["updatedAt"] = json!(stamp(&remote["updated_at"], (self.options.clock)()));
            store.save(&current)?;
        }
        self.task(id)?;
        if p.contains_key("pinned") || p.contains_key("archived") {
            self.store.lock().unwrap().set_preferences(
                id,
                &PreferencesPatch {
                    pinned: patch["pinned"].as_bool(),
                    archived: patch["archived"].as_bool(),
                },
                None,
            )?;
        }
        let updated = self.task(id)?;
        let _ = self.events.send(TaskEvent::Updated(updated.clone()));
        self.publish(id);
        Ok(updated)
    }
    pub async fn refresh(self: &Arc<Self>, requested: Option<&OpenmaScope>) -> Result<Vec<Value>> {
        if let Some(scope) = requested {
            return self.refresh_scope(scope).await;
        }
        let scopes: Vec<_> = self
            .account
            .connections()
            .iter()
            .map(OpenmaConnection::scope)
            .collect();
        let results =
            futures_util::future::join_all(scopes.iter().map(|s| self.refresh_scope(s))).await;
        for r in results {
            r?;
        }
        self.list(None)
    }
    async fn refresh_scope(&self, requested: &OpenmaScope) -> Result<Vec<Value>> {
        let connection = self.account.connection(Some(requested))?;
        let revisions: HashMap<String, i64> = self
            .list(Some(requested))?
            .iter()
            .map(|t| (string(t, "id").into(), t["revision"].as_i64().unwrap_or(0)))
            .collect();
        let client = self.client(&connection)?;
        let catalog = self.catalog(&connection).await?;
        let scope = connection.scope();
        for session in client.list_sessions().await? {
            self.check(&connection)?;
            if [
                string(&session, "id"),
                string(&session["agent"], "id"),
                string(&session, "environment_id"),
            ]
            .iter()
            .any(|s| s.is_empty())
            {
                continue;
            }
            let id = desktop_task_id(&scope, string(&session, "id"));
            let store = self.store.lock().unwrap();
            let previous = store.get(&id)?;
            if previous.as_ref().is_some_and(|p| {
                p["revision"].as_i64().unwrap_or(0) > *revisions.get(&id).unwrap_or(&0)
            }) {
                continue;
            }
            let env = catalog["environments"]
                .as_array()
                .and_then(|a| a.iter().find(|e| e["id"] == session["environment_id"]));
            let runtime = session["metadata"]["backchat.runtime_id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    env.and_then(|e| e["runtimeId"].as_str())
                        .filter(|s| !s.is_empty())
                });
            let runner = catalog["runners"]
                .as_array()
                .and_then(|a| a.iter().find(|r| r["id"] == json!(runtime)));
            let kind = if runtime.is_some()
                || env.is_some_and(|e| e["type"] == "self_hosted")
                || session["metadata"]["backchat.runtime_kind"] == "runner"
            {
                "runner"
            } else {
                "cloud"
            };
            let mut task = serde_json::to_value(&scope)?;
            task["id"] = json!(id);
            task["sessionId"] = session["id"].clone();
            task["title"] = if connection.provider.as_deref() == Some("cursor-cloud")
                && previous
                    .as_ref()
                    .is_some_and(|p| !string(p, "title").is_empty())
            {
                previous.as_ref().unwrap()["title"].clone()
            } else {
                session
                    .get("title")
                    .filter(|v| !v.is_null())
                    .unwrap_or(&session["id"])
                    .clone()
            };
            task["status"] = session["status"].clone();
            task["createdAt"] = json!(stamp(
                &session["created_at"],
                previous
                    .as_ref()
                    .and_then(|p| p["createdAt"].as_i64())
                    .unwrap_or_else(|| (self.options.clock)())
            ));
            task["updatedAt"] = json!(stamp(
                &session["updated_at"],
                previous
                    .as_ref()
                    .and_then(|p| p["updatedAt"].as_i64())
                    .unwrap_or_else(|| (self.options.clock)())
            ));
            task["afterSeq"] = json!(
                previous
                    .as_ref()
                    .and_then(|p| p["afterSeq"].as_i64())
                    .unwrap_or(0)
            );
            if let Some(provider) = &connection.provider {
                task["provider"] = json!(provider);
            }
            if connection.provider.as_deref() == Some("cursor-cloud") {
                let mut cursor = previous
                    .as_ref()
                    .and_then(|p| p.get("cursor"))
                    .cloned()
                    .unwrap_or(json!({}));
                for (key, field, only_empty) in [
                    ("backchat.cursor.repo", "repoUrl", true),
                    ("backchat.cursor.branch", "startingRef", true),
                    ("backchat.cursor.run", "latestRunId", false),
                    ("backchat.cursor.url", "url", false),
                ] {
                    if let Some(v) = session["metadata"][key].as_str().filter(|s| !s.is_empty()) {
                        if !only_empty || string(&cursor, field).is_empty() {
                            cursor[field] = json!(v);
                        }
                    }
                }
                task["cursor"] = cursor;
            }
            task["target"] =
                previous
                    .as_ref()
                    .and_then(|p| p.get("target"))
                    .cloned()
                    .unwrap_or_else(|| {
                        let mut t = serde_json::to_value(&scope).unwrap();
                        for (k, v) in [
                            ("kind", json!(kind)),
                            ("agentId", session["agent"]["id"].clone()),
                            (
                                "agentName",
                                session["agent"]
                                    .get("name")
                                    .filter(|v| !v.is_null())
                                    .unwrap_or(&session["agent"]["id"])
                                    .clone(),
                            ),
                            ("environmentId", session["environment_id"].clone()),
                            (
                                "environmentName",
                                env.and_then(|e| e.get("name"))
                                    .cloned()
                                    .unwrap_or(session["environment_id"].clone()),
                            ),
                            ("runtimeId", json!(runtime)),
                            (
                                "runtimeName",
                                runner.and_then(|r| r.get("name")).cloned().unwrap_or(json!(
                                    if kind == "runner" { "Runner" } else { "Cloud" }
                                )),
                            ),
                        ] {
                            t[k] = v;
                        }
                        t
                    });
            store.save(&task)?;
        }
        self.check(&connection)?;
        self.list(Some(&scope))
    }
    pub async fn create(self: &Arc<Self>, target: &Value, title: &str) -> Result<Value> {
        let connection = self.account.connection(Some(&scope(target)?))?;
        let client = self.client(&connection)?;
        let catalog = self.catalog(&connection).await?;
        let env = catalog["environments"]
            .as_array()
            .and_then(|a| a.iter().find(|e| e["id"] == target["environmentId"]))
            .context("The selected environment is no longer available")?;
        let (agent_name, runtime_name) = if target["kind"] == "cloud" {
            let agent = catalog["cloudAgents"]
                .as_array()
                .and_then(|a| a.iter().find(|a| a["id"] == target["agentId"]));
            if env["type"] != "cloud"
                || target.get("runtimeId") != Some(&Value::Null)
                || agent.is_none()
            {
                bail!("Choose an available cloud agent and environment")
            }
            (agent.unwrap()["name"].clone(), json!("Cloud"))
        } else {
            let runner = catalog["runners"]
                .as_array()
                .and_then(|a| a.iter().find(|a| a["id"] == target["runtimeId"]));
            let agent = runner
                .and_then(|r| r["agents"].as_array())
                .into_iter()
                .flatten()
                .flat_map(|a| a["bindings"].as_array().into_iter().flatten())
                .find(|a| a["id"] == target["agentId"]);
            if runner.is_none()
                || runner.unwrap()["status"] != "online"
                || agent.is_none()
                || env["runtimeId"] != runner.unwrap()["id"]
                || env["type"] != "self_hosted"
            {
                bail!("The selected runner or project environment is unavailable")
            }
            (
                agent.unwrap()["name"].clone(),
                runner.unwrap()["name"].clone(),
            )
        };
        self.check(&connection)?;
        let cursor = if connection.provider.as_deref() == Some("cursor-cloud") {
            Some(resolve_cursor_binding(&target["cursor"]).await?)
        } else {
            None
        };
        let mut input = json!({"agentId":target["agentId"],"environmentId":env["id"],"title":title,"metadata":{"backchat.runtime_kind":target["kind"],"backchat.runtime_id":target["runtimeId"].as_str().unwrap_or(""),"backchat.creation_id":uuid::Uuid::new_v4().to_string()}});
        if let Some(cursor) = &cursor {
            input["cursor"] = cursor.clone();
        }
        let session = client.create_remote_session(&input).await?;
        if string(&session, "id").is_empty() {
            bail!("OpenMA did not return a session ID")
        };
        let scope = connection.scope();
        let mut task = serde_json::to_value(&scope)?;
        let mut resolved = serde_json::to_value(&scope)?;
        for k in ["kind", "agentId", "runtimeId"] {
            resolved[k] = target[k].clone();
        }
        resolved["agentName"] = agent_name;
        resolved["environmentId"] = env["id"].clone();
        resolved["environmentName"] = env["name"].clone();
        resolved["runtimeName"] = runtime_name;
        if let Some(mut cursor) = cursor {
            resolved["cursor"] = cursor.clone();
            cursor["pendingCreate"] = json!(true);
            task["cursor"] = cursor;
        }
        task["target"] = resolved;
        task["id"] = json!(desktop_task_id(&scope, string(&session, "id")));
        task["sessionId"] = session["id"].clone();
        task["title"] = json!(title);
        task["status"] = session["status"].clone();
        task["afterSeq"] = json!(0);
        task["createdAt"] = json!(stamp(&session["created_at"], (self.options.clock)()));
        task["updatedAt"] = json!(stamp(&session["updated_at"], (self.options.clock)()));
        if let Some(provider) = &connection.provider {
            task["provider"] = json!(provider);
        }
        if self.closed.load(Ordering::SeqCst) {
            bail!("OpenMA client closed after task creation")
        };
        self.check(&connection)?;
        self.store.lock().unwrap().save(&task)?;
        self.snapshot(string(&task, "id"))
    }
    pub async fn environment(&self, id: &str) -> Result<Value> {
        let task = self.task(id)?;
        let connection = self.account.connection(Some(&scope(&task)?))?;
        let environment = string(&task["target"], "environmentId");
        if task["target"]["kind"] == "runner" {
            if let Some(resolve) = &self.options.runner_paths {
                if let Some(paths) = resolve(&task)? {
                    let result =
                        crate::task_environment::read_local_environment(Some(environment), &paths)
                            .await;
                    self.check(&connection)?;
                    return Ok(result);
                }
            }
        }
        let session = self
            .client(&connection)?
            .retrieve_session(string(&task, "sessionId"))
            .await?;
        self.check(&connection)?;
        if session["id"] != task["sessionId"]
            || session["environment_id"] != task["target"]["environmentId"]
        {
            bail!("Task environment changed")
        }
        Ok(crate::task_environment::configured_environment(
            environment,
            session["resources"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[]),
        ))
    }
    pub async fn files(&self, id: &str) -> Result<Vec<Value>> {
        let task = self.task(id)?;
        let connection = self.account.connection(Some(&scope(&task)?))?;
        let client = self.client(&connection)?;
        let result = crate::openma_files::OpenmaFiles {
            client: &client,
            session_id: string(&task, "sessionId"),
        }
        .list()
        .await?;
        self.check(&connection)?;
        Ok(result)
    }
    pub async fn preview_file(&self, id: &str, file: &str) -> Result<Value> {
        let task = self.task(id)?;
        let connection = self.account.connection(Some(&scope(&task)?))?;
        let client = self.client(&connection)?;
        let result = crate::openma_files::OpenmaFiles {
            client: &client,
            session_id: string(&task, "sessionId"),
        }
        .preview(file)
        .await?;
        self.check(&connection)?;
        Ok(result)
    }
    pub async fn read_file(&self, id: &str, file: &str) -> Result<crate::openma_files::RemoteFile> {
        let task = self.task(id)?;
        let connection = self.account.connection(Some(&scope(&task)?))?;
        let client = self.client(&connection)?;
        let result = crate::openma_files::OpenmaFiles {
            client: &client,
            session_id: string(&task, "sessionId"),
        }
        .read(file, crate::openma_files::DOWNLOAD_LIMIT)
        .await?;
        self.check(&connection)?;
        Ok(result)
    }
    pub fn snapshot(&self, id: &str) -> Result<Value> {
        let task = self.task(id)?;
        let store = self.store.lock().unwrap();
        let mut events = store.events(id)?;
        let operations = store.operations(id)?;
        drop(store);
        let observers = self.observers.lock().unwrap();
        let observer = observers.get(id);
        if let Some(o) = observer {
            events.extend(o.transient.clone());
        }
        let mut snapshot = json!({"task":task,"events":events,"operations":operations,"connection":observer.map(|o|o.connection.as_str()).unwrap_or("offline")});
        if let Some(error) = observer.and_then(|o| o.error.as_ref()) {
            snapshot["error"] = json!(error);
        }
        Ok(snapshot)
    }
    pub fn open_task(self: &Arc<Self>, id: &str, owner: &str) -> Result<Value> {
        let task = self.task(id)?;
        let mut observers = self.observers.lock().unwrap();
        if let Some(o) = observers.get_mut(id) {
            o.owners.insert(owner.into());
        } else {
            let (cancel, rx) = watch::channel(false);
            let generation = uuid::Uuid::new_v4().to_string();
            observers.insert(
                id.into(),
                Observer {
                    owners: HashSet::from([owner.into()]),
                    cancel,
                    connection: "connecting".into(),
                    transient: vec![],
                    error: None,
                    credentials: self.account.connection(Some(&scope(&task)?))?,
                    publish_pending: false,
                    generation: generation.clone(),
                },
            );
            let this = self.clone();
            let id = id.to_string();
            self.handle.spawn(async move {
                this.observe(id, generation, rx).await;
            });
        }
        drop(observers);
        self.snapshot(id)
    }
    fn publish(self: &Arc<Self>, id: &str) {
        let mut observers = self.observers.lock().unwrap();
        let Some(o) = observers.get_mut(id) else {
            return;
        };
        if o.publish_pending || self.closed.load(Ordering::SeqCst) {
            return;
        }
        o.publish_pending = true;
        let generation = o.generation.clone();
        let id = id.to_string();
        let this = self.clone();
        self.handle.spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            let valid = {
                let mut observers = this.observers.lock().unwrap();
                if let Some(o) = observers
                    .get_mut(&id)
                    .filter(|o| o.generation == generation)
                {
                    o.publish_pending = false;
                    true
                } else {
                    false
                }
            };
            if valid && !this.closed.load(Ordering::SeqCst) {
                if let Ok(snapshot) = this.snapshot(&id) {
                    let _ = this.events.send(TaskEvent::Snapshot(snapshot));
                }
            }
        });
    }
    fn valid_observer(&self, id: &str, generation: &str) -> bool {
        self.observers
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|o| o.generation == generation)
    }
    fn observer_status(
        self: &Arc<Self>,
        id: &str,
        generation: &str,
        connection: &str,
        error: Option<String>,
        clear: bool,
    ) {
        if let Some(o) = self
            .observers
            .lock()
            .unwrap()
            .get_mut(id)
            .filter(|o| o.generation == generation)
        {
            o.connection = connection.into();
            o.error = error;
            if clear {
                o.transient.clear();
            }
        }
        self.publish(id);
    }
    fn ingest(self: &Arc<Self>, id: &str, generation: &str, event: Value) -> Result<()> {
        let mut observers = self.observers.lock().unwrap();
        let Some(observer) = observers.get_mut(id).filter(|o| o.generation == generation) else {
            return Ok(());
        };
        let store = self.store.lock().unwrap();
        let mut flush = false;
        if event["canonical"].is_object() {
            let canonical = &event["canonical"];
            let kind = string(canonical, "type");
            if kind == "agent.message_chunk" {
                if !observer
                    .transient
                    .iter()
                    .any(|e| e.get("id") == event.get("id"))
                {
                    observer.transient.push(event.clone());
                }
            } else {
                store.append(id, &event)?;
                if kind == "agent.message" {
                    observer.transient.retain(|e| {
                        e["canonical"]["data"].is_object()
                            && e["canonical"]["data"].get("message_id")
                                != canonical["data"].get("message_id")
                    });
                }
                let mut task = store.get(id)?.context("Unknown OpenMA task")?;
                if task["provider"] == "cursor-cloud" {
                    let status = match kind {
                        "turn.started" | "turn.queued" => Some("running"),
                        "turn.completed" | "turn.failed" | "turn.cancelled" | "session.error" => {
                            Some("idle")
                        }
                        _ => None,
                    };
                    let git = if kind == "vendor.event" && canonical["data"]["name"] == "git" {
                        canonical["data"]["data"]["payload"]["branches"]
                            .as_array()
                            .and_then(|a| {
                                a.iter().find(|b| {
                                    !string(b, "branch").is_empty()
                                        || !string(b, "prUrl").is_empty()
                                })
                            })
                    } else {
                        None
                    };
                    if status.is_some() || git.is_some() {
                        if let Some(status) = status {
                            task["status"] = json!(status);
                            task["updatedAt"] = json!((self.options.clock)());
                        }
                        if !task["cursor"].is_object() {
                            task["cursor"] = json!({});
                        }
                        if let Some(git) = git {
                            for k in ["branch", "prUrl"] {
                                if !string(git, k).is_empty() {
                                    task["cursor"][k] = git[k].clone();
                                }
                            }
                        }
                        store.save(&task)?;
                    }
                    flush = status == Some("idle");
                } else {
                    let status = match kind {
                        "session.running" => Some("running"),
                        "session.idle" => Some("idle"),
                        "session.terminated" | "session.error" => Some("terminated"),
                        _ => None,
                    };
                    if let Some(status) = status {
                        task["status"] = json!(status);
                        task["updatedAt"] = json!((self.options.clock)());
                        store.save(&task)?;
                    }
                }
            }
        } else {
            let kind = string(&event, "type");
            if kind.starts_with("system.user_message_") {
                observer
                    .transient
                    .retain(|e| e.get("event_id") != event.get("event_id"));
                if kind == "system.user_message_pending" {
                    observer.transient.push(event.clone());
                }
            } else if kind.contains("_chunk") || kind.contains("_stream_") {
                let key = |v: &Value| {
                    v.get("message_id")
                        .or_else(|| v.get("thinking_id"))
                        .or_else(|| v.get("tool_use_id"))
                        .cloned()
                };
                let current = key(&event);
                if kind.ends_with("_stream_start") {
                    observer.transient.retain(|e| key(e) != current);
                }
                if let Some(prior) = observer
                    .transient
                    .iter_mut()
                    .find(|e| e["type"] == event["type"] && key(e) == current)
                    .filter(|_| event["delta"].is_string())
                {
                    prior["delta"] = json!(format!(
                        "{}{}",
                        string(prior, "delta"),
                        string(&event, "delta")
                    ));
                } else {
                    observer.transient.push(event.clone());
                }
            } else {
                let before = store.get(id)?.context("Unknown OpenMA task")?["afterSeq"]
                    .as_i64()
                    .unwrap_or(0);
                let added = store.append(id, &event)?;
                let key = event.get("message_id").or_else(|| event.get("thinking_id"));
                if key.is_some_and(|k| !k.is_null() && k != &json!("")) {
                    observer
                        .transient
                        .retain(|e| e.get("message_id").or_else(|| e.get("thinking_id")) != key);
                }
                if !string(&event, "id").is_empty() {
                    observer
                        .transient
                        .retain(|e| e.get("event_id") != event.get("id"));
                }
                let status = match kind {
                    "session.status_running" => Some("running"),
                    "session.status_idle" => Some("idle"),
                    "session.status_terminated" => Some("terminated"),
                    "session.status_rescheduled" => Some("rescheduling"),
                    _ => None,
                };
                if let Some(status) =
                    status.filter(|_| added && event["seq"].as_i64().is_none_or(|seq| seq > before))
                {
                    let mut task = store.get(id)?.context("Unknown OpenMA task")?;
                    task["status"] = json!(status);
                    task["updatedAt"] =
                        json!(stamp(&event["processed_at"], (self.options.clock)()));
                    store.save(&task)?;
                }
            }
        }
        drop(store);
        drop(observers);
        self.publish(id);
        if flush {
            self.queue_flush(id);
        }
        Ok(())
    }
    async fn observe(
        self: Arc<Self>,
        id: String,
        generation: String,
        mut stopped: watch::Receiver<bool>,
    ) {
        let mut retry = self.reconnect;
        while !*stopped.borrow()
            && !self.closed.load(Ordering::SeqCst)
            && self.valid_observer(&id, &generation)
        {
            let (attempt, rx) = watch::channel(false);
            let observer_stopped = stopped.clone();
            let work = async {
                let task = self.task(&id)?;
                let connection = self.account.connection(Some(&scope(&task)?))?;
                let client = self.client(&connection)?;
                self.observer_status(&id, &generation, "connecting", None, true);
                let (ready_tx, ready_rx) = oneshot::channel();
                let (events_tx, mut events_rx) = mpsc::unbounded_channel();
                let streaming = client.clone();
                let remote = string(&task, "sessionId").to_owned();
                let mut live = self.handle.spawn(async move {
                    streaming
                        .stream(
                            &remote,
                            rx,
                            move || {
                                let _ = ready_tx.send(());
                            },
                            move |event| {
                                let _ = events_tx.send(event);
                            },
                        )
                        .await
                });
                let ready = tokio::select! {ready=ready_rx=>ready.map_err(|_|anyhow!("OpenMA connection interrupted")),result=&mut live=>match result{Ok(Err(e))=>Err(e),Err(e)=>Err(anyhow!(e)),_=>Err(anyhow!("OpenMA connection interrupted"))}};
                if let Err(e) = ready {
                    let _ = attempt.send(true);
                    return Err(e);
                }
                let has_local = self
                    .store
                    .lock()
                    .unwrap()
                    .events(&id)?
                    .iter()
                    .any(|e| e["canonical"].is_object());
                for event in client
                    .history(string(&task, "sessionId"), has_local)
                    .await?
                {
                    if *observer_stopped.borrow() {
                        return Ok(());
                    }
                    self.ingest(&id, &generation, event)?;
                }
                let revision = self
                    .store
                    .lock()
                    .unwrap()
                    .get(&id)?
                    .map(|t| t["revision"].clone());
                let session = client.retrieve_session(string(&task, "sessionId")).await?;
                self.check(&connection)?;
                {
                    let store = self.store.lock().unwrap();
                    if let Some(mut current) = store.get(&id)? {
                        if Some(current["revision"].clone()) == revision {
                            current["status"] = session["status"].clone();
                            current["title"] = if task["provider"] == "cursor-cloud" {
                                task["title"].clone()
                            } else {
                                session
                                    .get("title")
                                    .filter(|v| !v.is_null())
                                    .unwrap_or(&task["title"])
                                    .clone()
                            };
                            current["updatedAt"] = json!(stamp(
                                &session["updated_at"],
                                task["updatedAt"].as_i64().unwrap_or(0)
                            ));
                            store.save(&current)?;
                        }
                    }
                }
                self.observer_status(&id, &generation, "online", None, false);
                while let Some(event) = events_rx.recv().await {
                    if *observer_stopped.borrow() {
                        return Ok(());
                    }
                    self.ingest(&id, &generation, event)?;
                    retry = self.reconnect;
                }
                match live.await {
                    Ok(Err(e)) => Err(e),
                    Err(e) => Err(anyhow!(e)),
                    _ => Err(anyhow!("OpenMA connection interrupted. Reconnecting…")),
                }
            };
            let result = tokio::select! {r=work=>r,_=stopped.changed()=>Ok(())};
            attempt.send_replace(true);
            if *stopped.borrow() || self.closed.load(Ordering::SeqCst) {
                return;
            }
            if let Err(e) = result {
                self.observer_status(&id, &generation, "offline", Some(e.to_string()), false);
            }
            tokio::select! {_=tokio::time::sleep(retry)=>{},_=stopped.changed()=>{}}
            retry = (retry * 2).min(Duration::from_secs(30));
        }
    }
    fn pending_messages(&self, id: &str) -> Result<Vec<Value>> {
        Ok(self
            .store
            .lock()
            .unwrap()
            .operations(id)?
            .into_iter()
            .filter(|o| o["state"] == "pending" && o["event"]["type"] == "user.message")
            .collect())
    }
    pub async fn send(self: &Arc<Self>, id: &str, operation: &str, text: &str) -> Result<()> {
        if text.trim().is_empty() {
            bail!("Enter a message")
        };
        if operation.is_empty() {
            bail!("Message operation ID is required")
        };
        let task = self.task(id)?;
        let mut event = json!({"type":"user.message","content":[{"type":"text","text":text}]});
        if task["provider"] == "cursor-cloud" {
            event["metadata"] = json!({"backchat.cursor.model":task["target"]["agentId"],"backchat.cursor.repo":task["cursor"]["repoUrl"].as_str().unwrap_or(""),"backchat.cursor.branch":task["cursor"]["startingRef"].as_str().unwrap_or(""),"backchat.cursor.title":task["title"]});
            if task["status"] == "running"
                || self.cursor_sending.lock().unwrap().contains(id)
                || !self.pending_messages(id)?.is_empty()
            {
                event["id"] = json!(operation);
                self.store
                    .lock()
                    .unwrap()
                    .begin_operation(id, operation, &event)?;
                self.publish(id);
                return Ok(());
            }
        }
        self.send_inner(id, operation, event, false).await
    }
    async fn send_inner(
        self: &Arc<Self>,
        id: &str,
        operation: &str,
        event: Value,
        existing: bool,
    ) -> Result<()> {
        let task = self.task(id)?;
        let cursor = task["provider"] == "cursor-cloud";
        if cursor {
            self.cursor_sending.lock().unwrap().insert(id.into());
        }
        let mut outgoing = event.clone();
        outgoing["id"] = json!(format!(
            "{}0",
            input_identity_prefix(
                string(&task, "workspaceId"),
                string(&task, "sessionId"),
                operation
            )
        ));
        self.task(id)?;
        if (!existing
            && !self
                .store
                .lock()
                .unwrap()
                .begin_operation(id, operation, &outgoing)?)
            || (existing
                && !self
                    .pending_messages(id)?
                    .iter()
                    .any(|o| o["id"] == operation))
        {
            if cursor {
                self.cursor_sending.lock().unwrap().remove(id);
            }
            return Ok(());
        }
        self.publish(id);
        let connection = self.account.connection(Some(&scope(&task)?))?;
        let result = self
            .client(&connection)?
            .send_event(string(&task, "sessionId"), &event, Some(operation))
            .await;
        let outcome = match result {
            Ok(result) => {
                if !self.closed.load(Ordering::SeqCst) {
                    let store = self.store.lock().unwrap();
                    store.settle_operation(id, operation, "accepted")?;
                    if cursor && event["type"] == "user.message" && result.get("runId").is_some() {
                        if let Some(mut current) = store.get(id)? {
                            current["status"] = json!("running");
                            if !current["cursor"].is_object() {
                                current["cursor"] = json!({});
                            }
                            current["cursor"]["pendingCreate"] = json!(false);
                            if !string(&result, "runId").is_empty() {
                                current["cursor"]["latestRunId"] = result["runId"].clone();
                            }
                            store.save(&current)?;
                        }
                    }
                }
                Ok(())
            }
            Err(error) => {
                let busy = error
                    .downcast_ref::<CursorRequestError>()
                    .is_some_and(CursorRequestError::busy);
                if !self.closed.load(Ordering::SeqCst) {
                    let store = self.store.lock().unwrap();
                    if busy {
                        if let Some(mut current) = store.get(id)? {
                            current["status"] = json!("running");
                            store.save(&current)?;
                        }
                    } else if error
                        .downcast_ref::<CursorRequestError>()
                        .is_some_and(CursorRequestError::definitely_rejected)
                        || error
                            .downcast_ref::<OpenmaRequestError>()
                            .is_some_and(OpenmaRequestError::definitely_rejected)
                    {
                        store.reject_operation(id, operation)?;
                    } else {
                        store.settle_operation(id, operation, "uncertain")?;
                    }
                }
                if busy { Ok(()) } else { Err(error) }
            }
        };
        if cursor {
            self.cursor_sending.lock().unwrap().remove(id);
        }
        self.publish(id);
        if cursor {
            self.queue_flush(id);
        }
        outcome
    }
    fn queue_flush(self: &Arc<Self>, id: &str) {
        self.handle.spawn(self.clone().flush(id.to_string()));
    }
    fn flush(self: Arc<Self>, id: String) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            if self.closed.load(Ordering::SeqCst)
                || self.cursor_sending.lock().unwrap().contains(&id)
            {
                return;
            }
            let task = self.store.lock().unwrap().get(&id).ok().flatten();
            let Some(task) =
                task.filter(|t| t["provider"] == "cursor-cloud" && t["status"] != "running")
            else {
                return;
            };
            let _ = task;
            let next = self
                .pending_messages(&id)
                .ok()
                .and_then(|a| a.into_iter().next());
            if let Some(next) = next {
                let _ = self
                    .send_inner(&id, string(&next, "id"), next["event"].clone(), true)
                    .await;
            }
        })
    }
    pub fn update_prompt_queue(self: &Arc<Self>, command: &Value) -> Result<()> {
        let id = string(command, "session_id");
        let task = self.task(id)?;
        if task["provider"] != "cursor-cloud" {
            bail!("This connection does not queue follow-ups")
        };
        match string(command, "action") {
            "steer" => return Ok(()),
            "clear" => {
                for op in self.pending_messages(id)? {
                    self.store
                        .lock()
                        .unwrap()
                        .remove_operation(id, string(&op, "id"))?;
                }
            }
            "remove" => self
                .store
                .lock()
                .unwrap()
                .remove_operation(id, string(command, "turn_id"))?,
            "update" => {
                let text = string(command, "text").trim();
                if text.is_empty() {
                    bail!("queued prompt text is required")
                };
                let Some(op) = self
                    .pending_messages(id)?
                    .into_iter()
                    .find(|o| o["id"] == command["turn_id"])
                else {
                    return Ok(());
                };
                let mut event = op["event"].clone();
                event["content"] = json!([{"type":"text","text":text}]);
                self.store
                    .lock()
                    .unwrap()
                    .replace_operation(id, string(&op, "id"), &event)?;
            }
            _ => self.store.lock().unwrap().reorder_operations(
                id,
                &command["turn_ids"]
                    .as_array()
                    .context("Invalid queue order")?
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect::<Vec<_>>(),
                None,
            )?,
        }
        self.publish(id);
        Ok(())
    }
    pub async fn interrupt(self: &Arc<Self>, id: &str) -> Result<()> {
        self.send_inner(
            id,
            &uuid::Uuid::new_v4().to_string(),
            json!({"type":"user.interrupt"}),
            false,
        )
        .await
    }
    pub async fn respond(
        self: &Arc<Self>,
        id: &str,
        request: &str,
        response: &Value,
    ) -> Result<()> {
        self.task(id)?;
        let events: Vec<Value> = self
            .store
            .lock()
            .unwrap()
            .events(id)?
            .into_iter()
            .map(|e| e.get("wire").filter(|v| !v.is_null()).cloned().unwrap_or(e))
            .collect();
        let pending = pending_actions(&events)
            .into_iter()
            .find(|p| p["id"] == request)
            .context("This OpenMA request is no longer pending")?;
        if response["type"] != pending["type"] {
            bail!("Response does not match the pending request")
        };
        let mut event = if response["type"] == "confirmation" {
            json!({"type":"user.tool_confirmation","tool_use_id":request,"result":response["result"]})
        } else {
            json!({"type":"user.custom_tool_result","custom_tool_use_id":request,"content":[{"type":"text","text":response["text"]}],"is_error":response["isError"]==true})
        };
        if let Some(thread) = pending["event"]["session_thread_id"].as_str() {
            event["session_thread_id"] = json!(thread);
        }
        self.send_inner(id, &format!("response:{request}"), event, false)
            .await
    }
    pub fn owns(&self, id: &str) -> bool {
        !self.closed.load(Ordering::SeqCst)
            && self.store.lock().unwrap().get(id).ok().flatten().is_some()
    }
    pub fn detach(&self, id: &str, owner: &str) {
        let stop = {
            let mut observers = self.observers.lock().unwrap();
            if let Some(o) = observers.get_mut(id) {
                o.owners.remove(owner);
                o.owners.is_empty()
            } else {
                false
            }
        };
        if stop {
            self.stop_observer(id);
        }
    }
    pub fn release_owner(&self, owner: &str) {
        let ids: Vec<String> = self.observers.lock().unwrap().keys().cloned().collect();
        for id in ids {
            self.detach(&id, owner);
        }
    }
    fn stop_observer(&self, id: &str) {
        if let Some(o) = self.observers.lock().unwrap().remove(id) {
            o.cancel.send_replace(true);
        }
    }
    pub fn resume(self: &Arc<Self>) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        let owners: Vec<_> = self
            .observers
            .lock()
            .unwrap()
            .iter()
            .map(|(id, o)| (id.clone(), o.owners.clone()))
            .collect();
        for (id, owners) in owners {
            self.stop_observer(&id);
            for owner in owners {
                let _ = self.open_task(&id, &owner);
            }
        }
    }
    pub fn stop(&self) {
        let ids: Vec<String> = self.observers.lock().unwrap().keys().cloned().collect();
        for id in ids {
            self.stop_observer(&id);
        }
    }
    pub fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.stop();
    }
}
