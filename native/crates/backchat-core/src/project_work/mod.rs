//! Native project-host, durable command inbox and immutable cloud routing.
//! Original authority: pinned @openmatter/project-host and Backchat project-*.ts.
mod execution;
mod goals;
mod mcp;
mod store;
use crate::{
    acp::AgentCommand,
    agents::AgentInfo,
    openma_account::OpenmaAccount,
    runtime::{Command, Event, RuntimeSender, SessionOptions, StartSession},
    storage::{ProjectInfo, SessionInput, SessionStore},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use store::{Claim, Store};
#[derive(Clone)]
pub struct ProjectWorkOptions {
    pub root: PathBuf,
    pub runtime: Option<RuntimeSender>,
    pub account: Option<Arc<OpenmaAccount>>,
    pub detect_agents: Option<Arc<dyn Fn() -> Vec<AgentInfo> + Send + Sync>>,
}
#[derive(Clone)]
struct AgentBinding {
    project: String,
    thread: String,
    role: String,
    run: Option<String>,
    token: String,
}
pub struct ProjectWork {
    options: ProjectWorkOptions,
    store: Mutex<Store>,
    client: reqwest::Client,
    active: Mutex<HashSet<String>>,
    thread_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    bindings: Mutex<HashMap<String, AgentBinding>>,
    origin: Mutex<String>,
    primed: Mutex<HashSet<String>>,
    started: std::sync::atomic::AtomicBool,
}
impl ProjectWork {
    pub fn shared(
        root: &Path,
        runtime: Option<RuntimeSender>,
        account: Option<Arc<OpenmaAccount>>,
    ) -> Result<Arc<Self>> {
        static SHARED: OnceLock<Mutex<HashMap<PathBuf, Arc<ProjectWork>>>> = OnceLock::new();
        std::fs::create_dir_all(root)?;
        let root = root.canonicalize()?;
        let mut shared = SHARED.get_or_init(Default::default).lock().unwrap();
        if let Some(service) = shared.get(&root) {
            return Ok(service.clone());
        }
        let service = Self::open(ProjectWorkOptions {
            root: root.clone(),
            runtime,
            account,
            detect_agents: None,
        })?;
        service.start()?;
        shared.insert(root.into(), service.clone());
        Ok(service)
    }
    pub fn open(options: ProjectWorkOptions) -> Result<Arc<Self>> {
        let store = Store::open(&options.root.join("backchat/projects"))?;
        Ok(Arc::new(Self {
            options,
            store: Mutex::new(store),
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(30))
                .build()?,
            active: Mutex::new(HashSet::new()),
            thread_locks: Mutex::new(HashMap::new()),
            bindings: Mutex::new(HashMap::new()),
            origin: Mutex::new(String::new()),
            primed: Mutex::new(HashSet::new()),
            started: false.into(),
        }))
    }
    pub fn start(self: &Arc<Self>) -> Result<()> {
        if self.started.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return Ok(());
        }
        let weak = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("backchat-projects".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("Project executor");
                runtime.block_on(async move {
                    let Some(service) = weak.upgrade() else {
                        return;
                    };
                    if let Err(error) = service.start_mcp().await {
                        eprintln!("Project tools failed to start: {error:#}");
                    }
                    drop(service);
                    loop {
                        let Some(service) = weak.upgrade() else { break };
                        let _ = service.schedule().await;
                        drop(service);
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                });
            })?;
        Ok(())
    }
    pub fn project(&self, id: &str) -> Result<ProjectInfo> {
        SessionStore::open(self.options.root.join("sessions.db"))?
            .get_project(id)?
            .context("Unknown project")
    }
    pub fn config(&self, id: &str) -> Result<Option<Value>> {
        self.store.lock().unwrap().config(id)
    }
    pub fn run_config(&self, project: &str, command: &str) -> Result<Value> {
        let key = format!("{project}:message:{command}");
        Ok(self
            .store
            .lock()
            .unwrap()
            .json(
                "SELECT data FROM openmatter_project_commands WHERE id=?",
                &key,
            )?
            .and_then(|v| v.get("configOverrides").cloned())
            .unwrap_or(json!({})))
    }
    pub fn local_view(&self, id: &str) -> Result<Value> {
        let project = self.project(id)?;
        let store = self.store.lock().unwrap();
        store.reconcile()?;
        let error:Option<String>=store.db.query_row("SELECT error FROM openmatter_project_commands WHERE project_id=? AND error IS NOT NULL ORDER BY rowid DESC LIMIT 1",[id],|r|r.get(0)).optional()?;
        let sessions = SessionStore::open(self.options.root.join("sessions.db"))?;
        Ok(
            json!({"project":project,"config":store.config(id)?,"facts":store.facts(id)?,"workspaces":crate::project_workspace::list(&store.db,id)?,"pending":store.pending(id)?,"error":error,"external_coordinators":sessions.list_external_coordinators(Some(id))?,"external_tasks":sessions.list_external_tasks(Some(id),None)?}),
        )
    }
    pub async fn view(&self, id: &str) -> Result<Value> {
        let binding = self.store.lock().unwrap().binding(id)?;
        if let Some(binding) = binding {
            match self
                .remote(
                    &binding,
                    &format!("/projects/{}", encode(id)),
                    reqwest::Method::GET,
                    None,
                )
                .await
            {
                Ok(view) => Ok(view),
                Err(error) => {
                    let mut view = self.local_view(id)?;
                    view["config"] = binding["config"].clone();
                    view["error"] = json!(error.to_string());
                    Ok(view)
                }
            }
        } else {
            self.local_view(id)
        }
    }
    pub fn save_local(&self, config: Value) -> Result<Value> {
        let id = config["projectId"].as_str().context("Unknown project")?;
        self.project(id)?;
        let config = coordinator_config(id, Some(&config));
        validate_config(&config)?;
        let store = self.store.lock().unwrap();
        ensure!(
            store.binding(id)?.is_none(),
            "A cloud project cannot change execution location. Create a separate project."
        );
        ensure!(
            store.pending(id)? == 0,
            "Wait for pending project work before changing its configuration"
        );
        store.db.execute("INSERT INTO openmatter_project_config VALUES(?,?) ON CONFLICT(project_id) DO UPDATE SET data=excluded.data",params![id,config.to_string()])?;
        Ok(config)
    }
    pub async fn save(&self, config: Value) -> Result<Value> {
        let id = config["projectId"]
            .as_str()
            .context("Unknown project")?
            .to_string();
        let config = coordinator_config(&id, Some(&config));
        if config["execution"]["kind"] != "cloud" {
            return self.save_local(config);
        }
        validate_config(&config)?;
        let mut scope = config["execution"].clone();
        scope
            .as_object_mut()
            .context("Invalid project execution")?
            .remove("kind");
        let scope_t = serde_json::from_value(scope.clone())?;
        let account = self
            .options
            .account
            .as_ref()
            .context("OpenMA login required")?;
        let connection = account.connection(Some(&scope_t))?;
        ensure!(connection.provider.is_none(), "Choose an OpenMA workspace");
        let previous = self.store.lock().unwrap().binding(&id)?;
        let binding = if let Some(previous) = previous {
            ensure!(
                previous["scope"] == scope,
                "A cloud project cannot change its OpenMA workspace"
            );
            previous
        } else {
            let view = self.local_view(&id)?;
            ensure!(
                view["pending"] == 0
                    && view["facts"]["events"]
                        .as_array()
                        .is_none_or(|a| a.is_empty()),
                "This project already has local work. Create a separate cloud project."
            );
            let raw = std::env::var("BACKCHAT_PROJECT_WORKER_URL")
                .context("Set BACKCHAT_PROJECT_WORKER_URL to your deployed Projects worker")?;
            let url = url::Url::parse(&raw)?;
            ensure!(
                ["http", "https"].contains(&url.scheme())
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none(),
                "Invalid Projects worker URL"
            );
            ensure!(
                url.scheme() == "https"
                    || matches!(
                        url.host_str(),
                        Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
                    ),
                "Remote Projects workers require HTTPS"
            );
            let base = url.as_str().trim_end_matches('/');
            let response = self
                .client
                .get(format!("{base}/info"))
                .timeout(Duration::from_secs(10))
                .send()
                .await?;
            ensure!(
                response.status().is_success(),
                "Projects worker is unavailable"
            );
            let info: Value = response.json().await?;
            ensure!(
                info["workspaceId"] == scope["workspaceId"]
                    && info["openmaUrl"].as_str().map(|s| s.trim_end_matches('/'))
                        == scope["baseUrl"].as_str().map(|s| s.trim_end_matches('/')),
                "Projects worker belongs to a different OpenMA workspace"
            );
            json!({"url":base,"scope":scope})
        };
        let project = self.project(&id)?;
        let mut saved = binding.clone();
        saved["config"] = config.clone();
        self.store.lock().unwrap().db.execute("INSERT INTO backchat_project_cloud VALUES(?,?) ON CONFLICT(project_id) DO UPDATE SET data=excluded.data",params![id,saved.to_string()])?;
        self.remote(
            &binding,
            &format!("/projects/{}", encode(&id)),
            reqwest::Method::PUT,
            Some(json!({"project":project,"config":config})),
        )
        .await
    }
    async fn remote(
        &self,
        binding: &Value,
        path: &str,
        method: reqwest::Method,
        body: Option<Value>,
    ) -> Result<Value> {
        let scope = serde_json::from_value(binding["scope"].clone())?;
        let connection = self
            .options
            .account
            .as_ref()
            .context("OpenMA login required")?
            .connection(Some(&scope))?;
        ensure!(
            connection.provider.is_none(),
            "Projects worker requires an OpenMA connection"
        );
        let mut request = self
            .client
            .request(
                method,
                format!(
                    "{}{path}",
                    binding["url"]
                        .as_str()
                        .context("Invalid project cloud URL")?
                ),
            )
            .bearer_auth(&connection.api_key)
            .header("x-active-tenant", &connection.workspace_id)
            .header("content-type", "application/json");
        if let Some(body) = body {
            request = request.json(&body)
        }
        let response = request.send().await?;
        let status = response.status();
        let body: Value = response.json().await.unwrap_or(json!({}));
        ensure!(
            status.is_success(),
            "{}",
            body["error"]
                .as_str()
                .map(String::from)
                .unwrap_or(format!("Projects worker returned {}", status.as_u16()))
        );
        Ok(body)
    }
    pub async fn remove(&self, id: &str) -> Result<()> {
        let binding = self.store.lock().unwrap().binding(id)?;
        if let Some(binding) = binding {
            self.remote(
                &binding,
                &format!("/projects/{}", encode(id)),
                reqwest::Method::DELETE,
                None,
            )
            .await?;
            self.store.lock().unwrap().db.execute(
                "DELETE FROM backchat_project_cloud WHERE project_id=?",
                [id],
            )?;
        } else {
            ensure!(
                self.store.lock().unwrap().pending(id)? == 0,
                "Wait for pending project work before deleting the project"
            );
        }
        SessionStore::open(self.options.root.join("sessions.db"))?.delete_project(id)?;
        Ok(())
    }
    pub async fn submit(&self, mut input: Value) -> Result<()> {
        snapshot_attachments(&mut input)?;
        let id = input["projectId"]
            .as_str()
            .context("Unknown project")?
            .to_string();
        let binding = self.store.lock().unwrap().binding(&id)?;
        if let Some(binding) = binding {
            self.remote(
                &binding,
                &format!("/projects/{}/commands", encode(&id)),
                reqwest::Method::POST,
                Some(input),
            )
            .await?;
            return Ok(());
        }
        self.submit_local(input)
    }
    pub fn submit_local(&self, input: Value) -> Result<()> {
        let id = input["projectId"].as_str().context("Unknown project")?;
        self.project(id)?;
        let mut config = self.config(id)?;
        let selected = input["agentId"].as_str().unwrap_or_default().trim();
        if !selected.is_empty()
            && config
                .as_ref()
                .is_none_or(|v| v["coordinatorAgent"] != selected)
            && self
                .store
                .lock()
                .unwrap()
                .rows("session", Some(id))?
                .is_empty()
        {
            let mut next = coordinator_config(id, config.as_ref());
            next["coordinatorAgent"] = json!(selected);
            config = Some(self.save_local(next)?);
        }
        let config = config.context("Configure this project first")?;
        ensure!(
            !config["coordinatorAgent"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .is_empty()
                && !config["workerAgent"]
                    .as_str()
                    .unwrap_or_default()
                    .trim()
                    .is_empty(),
            "Choose both agents before starting work"
        );
        let kind = input["type"].as_str().unwrap_or_default();
        ensure!(
            ["message", "delegate", "steer", "cancel", "complete"].contains(&kind),
            "Invalid project command"
        );
        let command = input["commandId"]
            .as_str()
            .context("Enter a message under 100 KB")?;
        let text = input["text"]
            .as_str()
            .context("Enter a message under 100 KB")?;
        validate_attachments(input.get("attachments"))?;
        let attached = input["attachments"]
            .as_array()
            .is_some_and(|a| !a.is_empty());
        ensure!(
            !command.trim().is_empty()
                && (!text.trim().is_empty() || attached)
                && text.encode_utf16().count() <= 100000,
            "Enter a message under 100 KB"
        );
        ensure!(
            !attached || ["message", "delegate", "steer"].contains(&kind),
            "Attachments are only supported on messages and worker instructions"
        );
        ensure!(
            config["continuity"] != "per-run"
                || input["runId"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty()),
            "Choose an isolated run"
        );
        let key = if kind == "message" {
            format!("{id}:message:{command}")
        } else {
            format!("project-command:{id}:{command}")
        };
        let at = now();
        let mut event = if kind == "message" {
            json!({"schemaVersion":"0.1","id":key,"idempotencyKey":key,"type":"project.message","occurredAt":at,"receivedAt":at,"source":{"provider":"project","authority":"project-host","conversationId":id},"payload":{"text":text}})
        } else {
            let worker = input["workerId"].as_str().unwrap_or_default().trim();
            ensure!(
                kind == "complete" || !worker.is_empty(),
                "Choose a worker ID"
            );
            let (ty, payload) = match kind {
                "delegate" => (
                    "worker.requested",
                    json!({"workerId":worker,"task":if text.is_empty(){"Review the attached files."}else{text.trim()}}),
                ),
                "steer" => (
                    "worker.steered",
                    json!({"workerId":worker,"instruction":if text.is_empty(){"Review the attached files."}else{text.trim()}}),
                ),
                "cancel" => (
                    "worker.cancel.requested",
                    json!({"workerId":worker,"reason":text}),
                ),
                _ => ("project.completed", json!({"summary":text.trim()})),
            };
            json!({"schemaVersion":"0.1","id":format!("{id}:{command}"),"idempotencyKey":key,"type":ty,"scopeId":id,"authority":"project-host","occurredAt":at,"payload":payload})
        };
        if attached {
            event["payload"]["attachments"] = input["attachments"].clone()
        }
        if let Some(run) = input.get("runId") {
            if kind == "message" {
                event["payload"]["runId"] = run.clone()
            } else {
                event["runId"] = run.clone()
            }
        }
        let store = self.store.lock().unwrap();
        store.reconcile()?;
        if let Some(old) = store.json(
            "SELECT data FROM openmatter_project_commands WHERE id=?",
            &key,
        )? {
            if kind == "message" {
                ensure!(
                    old.get("configOverrides").unwrap_or(&json!({}))
                        == input.get("configOverrides").unwrap_or(&json!({})),
                    "Message ID was reused for different run options"
                );
                for field in ["projectId", "type", "text", "runId"] {
                    ensure!(
                        old.get(field) == input.get(field),
                        "Message ID was reused for different input"
                    );
                }
                ensure!(
                    old.get("attachments").unwrap_or(&json!([]))
                        == input.get("attachments").unwrap_or(&json!([])),
                    "Message ID was reused for different input"
                );
            } else {
                ensure!(
                    old["type"] == event["type"]
                        && old["payload"] == event["payload"]
                        && old.get("runId") == event.get("runId"),
                    "Command ID was reused for different input"
                );
            }
            return Ok(());
        }
        let durable = if kind == "message" { &input } else { &event };
        store.enqueue(&key, id, durable, &event, kind != "message")
    }
    pub async fn drain(self: &Arc<Self>) -> Result<()> {
        self.schedule().await?;
        while !self.active.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok(())
    }
}
pub fn coordinator_config(id: &str, config: Option<&Value>) -> Value {
    let mut value = json!({"projectId":id,"description":"","instructions":"","context":"","resources":[],"coordinatorAgent":"","workerAgent":"","continuity":"per-scope","controls":[]});
    if let Some(config) = config.and_then(Value::as_object) {
        for (k, v) in config {
            value[k] = v.clone()
        }
    }
    if value["workerAgent"].as_str().is_none_or(|s| s.is_empty()) {
        value["workerAgent"] = value["coordinatorAgent"].clone()
    }
    value["controls"] = json!(["delegate", "steer", "cancel", "complete"]);
    value
}
pub fn validate_config(c: &Value) -> Result<()> {
    let co = c["coordinatorAgent"]
        .as_str()
        .context("Invalid agent selection")?;
    let worker = c["workerAgent"]
        .as_str()
        .context("Invalid agent selection")?;
    ensure!(
        co.trim().is_empty() == worker.trim().is_empty(),
        "Choose both agents, or leave both empty for a draft"
    );
    ensure!(
        matches!(c["continuity"].as_str(), Some("per-scope" | "per-run")),
        "Invalid continuity"
    );
    ensure!(
        c["controls"]
            .as_array()
            .is_some_and(|a| a.iter().all(|v| matches!(
                v.as_str(),
                Some("delegate" | "steer" | "cancel" | "complete")
            ))),
        "Invalid controls"
    );
    ensure!(
        c["resources"].as_array().is_some_and(|a| a.len() <= 30
            && a.iter()
                .all(|r| r["id"].as_str().is_some_and(|s| !s.is_empty())
                    && r["name"].as_str().is_some_and(|s| !s.is_empty())
                    && r["text"].is_string())),
        "Invalid project resources"
    );
    for key in ["instructions", "context", "description"] {
        ensure!(c[key].is_string(), "Invalid project text");
    }
    if let Some(base) = c.get("baseRef") {
        ensure!(
            base.as_str()
                .is_some_and(|s| s.encode_utf16().count() <= 256),
            "Invalid base reference"
        );
    }
    if let Some(repos) = c.get("repositories") {
        let repos = repos
            .as_array()
            .filter(|r| r.len() <= 8)
            .context("Choose up to eight repositories")?;
        for repo in repos {
            let address = repo["url"]
                .as_str()
                .filter(|s| s.encode_utf16().count() <= 2048)
                .context("Invalid repository configuration")?;
            if let Some(base) = repo.get("baseRef") {
                ensure!(
                    base.as_str()
                        .is_some_and(|s| s.encode_utf16().count() <= 256),
                    "Invalid repository configuration"
                )
            }
            let url = url::Url::parse(address)?;
            ensure!(
                url.scheme() == "https"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none(),
                "Use an HTTPS repository URL without credentials"
            );
        }
    }
    ensure!(
        c.to_string().encode_utf16().count() <= 512000,
        "Project context must be under 512 KB"
    );
    Ok(())
}
fn snapshot_attachments(input: &mut Value) -> Result<()> {
    use base64::Engine;
    let Some(files) = input.get_mut("attachments").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    ensure!(files.len() <= 20, "Attach up to 20 files");
    let mut total = 0;
    for file in files.iter_mut() {
        if file.get("data").is_none() {
            let path = file["path"]
                .as_str()
                .context("Invalid project attachment path")?;
            let meta = std::fs::metadata(path)?;
            ensure!(
                meta.is_file() && total + meta.len() <= 20971520,
                "Attachments must be files totaling 20 MB or less"
            );
            let data = std::fs::read(path)?;
            total += data.len() as u64;
            file["data"] = json!(base64::engine::general_purpose::STANDARD.encode(data));
        }
        if file["mimeType"].as_str().is_none_or(|s| s.is_empty()) {
            file["mimeType"] = json!("application/octet-stream")
        }
        file.as_object_mut()
            .unwrap()
            .retain(|k, _| ["id", "name", "kind", "mimeType", "data"].contains(&k.as_str()));
    }
    validate_attachments(Some(&json!(files)))
}
fn validate_attachments(value: Option<&Value>) -> Result<()> {
    use base64::Engine;
    let Some(value) = value else { return Ok(()) };
    let files = value
        .as_array()
        .filter(|a| a.len() <= 20)
        .context("Attach up to 20 files")?;
    let mut ids = HashSet::new();
    let mut total = 0;
    for file in files {
        let id = file["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("Invalid project attachment")?;
        ensure!(
            ids.insert(id)
                && file["name"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty() && s.encode_utf16().count() <= 255)
                && matches!(file["kind"].as_str(), Some("image" | "file"))
                && file["mimeType"].as_str().is_some_and(|s| !s.is_empty()),
            "Invalid project attachment"
        );
        let data = file["data"]
            .as_str()
            .context("Invalid project attachment")?;
        ensure!(data.len() % 4 == 0, "Invalid project attachment");
        total += base64::engine::general_purpose::STANDARD
            .decode(data)?
            .len();
        ensure!(total <= 20971520, "Attachments must total 20 MB or less");
    }
    Ok(())
}
fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
fn encode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}
pub fn work_thread(project: &str, run: Option<&str>, worker: Option<&str>) -> String {
    format!(
        "project:{project}{}:{}",
        run.map(|r| format!(":run:{r}")).unwrap_or_default(),
        worker
            .map(|w| format!("worker:{w}"))
            .unwrap_or("coordinator".into())
    )
}
