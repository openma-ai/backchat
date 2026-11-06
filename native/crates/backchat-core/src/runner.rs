//! Opt-in native OpenMA runner. Existing CLI daemon ownership is never taken over.
use crate::{
    agents::AgentInfo,
    openma_account::{OpenmaAccount, OpenmaConnection, browser_handoff, openma_base_url},
    project_environments::{ProjectEnvironments, RunnerSession},
    runner_outbox::private,
    runtime::{Event, RuntimeSender},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{mpsc, watch};
pub type OpenUrl =
    Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send + Sync>;
pub type DetectAgents = Arc<dyn Fn() -> Vec<AgentInfo> + Send + Sync>;
#[derive(Clone)]
pub struct RunnerOptions {
    pub directory: PathBuf,
    pub bridge_directory: PathBuf,
    pub session_store_path: PathBuf,
    pub account: Arc<OpenmaAccount>,
    pub bindings: Arc<ProjectEnvironments>,
    pub runtime: RuntimeSender,
    pub detect_agents: DetectAgents,
    pub version: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunnerTenant {
    pub id: String,
    pub name: String,
    pub agent_api_key: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunnerCredentials {
    #[serde(default)]
    pub v: u32,
    pub server_url: String,
    pub token: String,
    pub machine_id: String,
    pub runtime_id: String,
    #[serde(default)]
    pub tenants: Vec<RunnerTenant>,
}
#[derive(Debug)]
pub struct AuthorizationError(pub String);
impl std::fmt::Display for AuthorizationError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for AuthorizationError {}
pub(crate) struct RunnerShared {
    pub options: RunnerOptions,
    pub state: watch::Sender<Value>,
    pub generation: watch::Sender<u64>,
    pub epoch: AtomicU64,
    pub bridge: Mutex<Option<mpsc::UnboundedSender<crate::runner_bridge::BridgeCommand>>>,
    pub owned: Mutex<std::collections::HashSet<String>>,
    pub owner: Mutex<Option<Value>>,
    pub operation: Mutex<bool>,
    pub client: reqwest::Client,
    pub bound: tokio::sync::broadcast::Sender<RunnerSession>,
}
pub struct Runner {
    shared: Arc<RunnerShared>,
    executor: tokio::runtime::Handle,
    shutdown: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}
impl Runner {
    pub fn new(options: RunnerOptions) -> Result<Self> {
        let (state, _) = watch::channel(
            json!({"enabled":false,"hosting":null,"status":"disabled","runtimeId":null,"machineId":null}),
        );
        let (generation, _) = watch::channel(0);
        let (bound, _) = tokio::sync::broadcast::channel(128);
        let shared = Arc::new(RunnerShared {
            options,
            state,
            generation,
            epoch: AtomicU64::new(0),
            bridge: Mutex::new(None),
            owned: Mutex::new(Default::default()),
            owner: Mutex::new(None),
            operation: Mutex::new(false),
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()?,
            bound,
        });
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let (shutdown, ending) = tokio::sync::oneshot::channel();
        std::thread::Builder::new()
            .name("backchat-runner".into())
            .spawn(move || {
                match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => {
                        let _ = tx.send(Ok(runtime.handle().clone()));
                        runtime.block_on(async {
                            let _ = ending.await;
                        });
                    }
                    Err(error) => {
                        let _ = tx.send(Err(error));
                    }
                }
            })?;
        let executor = rx.recv().context("Runner executor failed to start")??;
        let mut runtime_events = shared.options.runtime.subscribe();
        let observer = Arc::downgrade(&shared);
        executor.spawn(async move {
            while let Some(event) = runtime_events.recv().await {
                let Some(shared) = observer.upgrade() else {
                    break;
                };
                shared.route_runtime_event(event);
            }
        });
        Ok(Self {
            shared,
            executor,
            shutdown: Mutex::new(Some(shutdown)),
        })
    }
    pub fn state(&self) -> Value {
        self.shared.state.borrow().clone()
    }
    pub fn subscribe(&self) -> watch::Receiver<Value> {
        self.shared.state.subscribe()
    }
    pub fn subscribe_sessions(&self) -> tokio::sync::broadcast::Receiver<RunnerSession> {
        self.shared.bound.subscribe()
    }
    pub async fn enable(&self, open_url: OpenUrl) -> Result<()> {
        let shared = self.shared.clone();
        self.executor
            .spawn(async move { enable(shared, open_url).await })
            .await?
    }
    pub async fn restore(&self, open_url: OpenUrl) -> Result<()> {
        let prefs = read_json(&self.shared.options.directory.join("runner.json"))?;
        if prefs["enabled"] == true {
            if let Ok(connection) = self.shared.options.account.connection(None) {
                if prefs["owner"]["userId"] == connection.user_id
                    && prefs["owner"]["baseUrl"] == connection.base_url
                {
                    return self.enable(open_url).await;
                }
            }
        }
        Ok(())
    }
    pub fn stop(&self) {
        self.shared.stop();
    }
    pub fn disable(&self) -> Result<()> {
        self.stop();
        self.shared.persist()
    }
    pub fn resume(&self) {
        if let Some(bridge) = self.shared.bridge.lock().unwrap().as_ref() {
            let _ = bridge.send(crate::runner_bridge::BridgeCommand::Reconnect);
        }
    }
    /// Runtime events are forwarded once by a dedicated process-owned subscription.
    /// True only suppresses a duplicate local permission card; keep normal persistence.
    pub fn handle_runtime_event(&self, event: &Event) -> bool {
        matches!(event,Event::Request{local_id,method,..}if method=="session/request_permission"&&self.shared.owned.lock().unwrap().contains(local_id))
    }
    pub fn management_url(&self) -> Result<String> {
        let c = self.shared.options.account.connection(None)?;
        Ok(format!(
            "{}/settings/runtimes",
            c.base_url.trim_end_matches('/')
        ))
    }
}
impl Drop for Runner {
    fn drop(&mut self) {
        self.stop();
        if let Some(shutdown) = self.shutdown.lock().unwrap().take() {
            let _ = shutdown.send(());
        }
    }
}
impl RunnerShared {
    fn route_runtime_event(&self, event: Event) {
        let Some(id) = event.local_id() else { return };
        if !self.owned.lock().unwrap().contains(id) {
            return;
        }
        if self.state.borrow()["enabled"] != true {
            if let Event::Request {
                local_id,
                request_id,
                method,
                ..
            } = event
            {
                if method == "session/request_permission" {
                    let _ = self.options.runtime.send(crate::runtime::Command::Reply {
                        local_id,
                        request_id,
                        result: json!({"outcome":{"outcome":"cancelled"}}),
                    });
                }
            }
        } else if let Some(bridge) = self.bridge.lock().unwrap().as_ref() {
            let _ = bridge.send(crate::runner_bridge::BridgeCommand::Runtime(event));
        }
    }

    pub fn update(&self, patch: Value) {
        self.state.send_modify(|state| {
            if let Some(patch) = patch.as_object() {
                for (key, value) in patch {
                    if key == "message" && value.is_null() {
                        state.as_object_mut().unwrap().remove(key);
                    } else {
                        state[key] = value.clone();
                    }
                }
            }
        });
    }
    pub fn stop(&self) {
        let epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.generation.send_replace(epoch);
        if let Some(bridge) = self.bridge.lock().unwrap().take() {
            let _ = bridge.send(crate::runner_bridge::BridgeCommand::Stop);
        }
        self.update(json!({"enabled":false,"hosting":null,"status":"disabled","message":null}));
    }
    pub fn current(&self, epoch: u64) -> bool {
        self.epoch.load(Ordering::SeqCst) == epoch
    }
    fn check(&self, epoch: u64, connection: &OpenmaConnection) -> Result<()> {
        ensure!(self.current(epoch), "Runner connection cancelled");
        self.options.account.assert_connection(connection)?;
        let current = self.options.account.connection(None)?;
        ensure!(
            current.user_id == connection.user_id
                && current.base_url == connection.base_url
                && current.workspace_id == connection.workspace_id,
            "OpenMA account or workspace changed"
        );
        Ok(())
    }
    fn persist(&self) -> Result<()> {
        let state = self.state.borrow();
        save_private(
            &self.options.directory,
            "runner.json",
            &json!({"enabled":state["enabled"],"owner":self.owner.lock().unwrap().clone()}),
        )
    }
    pub async fn request(
        &self,
        method: Method,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Value> {
        let mut request = self
            .client
            .request(method, url)
            .header("content-type", "application/json");
        for (k, v) in headers {
            request = request.header(*k, *v);
        }
        if let Some(body) = body {
            request = request.json(body)
        }
        let response = request
            .send()
            .await
            .map_err(|_| anyhow!("OpenMA runner connection interrupted"))?;
        if matches!(
            response.status(),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ) {
            return Err(AuthorizationError(
                "Runner authorization expired. Reconnect this machine.".into(),
            )
            .into());
        }
        ensure!(
            response.status().is_success(),
            "OpenMA runner request failed ({})",
            response.status().as_u16()
        );
        response
            .json()
            .await
            .context("OpenMA runner response was not JSON")
    }
    pub fn observe(
        self: &Arc<Self>,
        credentials: RunnerCredentials,
        connection: OpenmaConnection,
        epoch: u64,
    ) {
        let shared = self.clone();
        tokio::spawn(async move {
            let mut cancelled = shared.generation.subscribe();
            loop {
                tokio::select! {_=tokio::time::sleep(Duration::from_secs(10))=>{},_=cancelled.changed()=>break}
                if !shared.current(epoch) {
                    break;
                }
                let Ok(current) = shared.options.account.connection(None) else {
                    shared.stop();
                    break;
                };
                if current.user_id != connection.user_id || current.base_url != connection.base_url
                {
                    shared.stop();
                    break;
                }
                let result = tokio::time::timeout(
                    Duration::from_secs(10),
                    shared.request(
                        Method::GET,
                        &format!("{}/agents/runtime/me", connection.base_url),
                        &[("authorization", &format!("Bearer {}", credentials.token))],
                        None,
                    ),
                )
                .await
                .map_err(|_| anyhow!("Runner connection interrupted"))
                .and_then(|r| r)
                .and_then(|identity| {
                    verify_identity(&identity, &credentials, &current.workspace_id)?;
                    Ok(identity)
                });
                if !shared.current(epoch) {
                    break;
                }
                match result{Ok(identity)=>shared.update(json!({"status":if runtime_online(&identity){"online"}else{"offline"},"message":null})),Err(error)=>{if error.downcast_ref::<AuthorizationError>().is_some(){shared.stop();shared.update(json!({"status":"expired","message":error.to_string()}));break}else{shared.update(json!({"status":"offline","message":error.to_string()}));}}}
            }
        });
    }
}
async fn enable(shared: Arc<RunnerShared>, open_url: OpenUrl) -> Result<()> {
    let connection = shared.options.account.connection(None)?;
    ensure!(
        connection.can_manage_runtimes != Some(false),
        "Connecting a local runner requires an OpenMA user API key"
    );
    ensure!(
        connection.provider.is_none(),
        "Local runners require an OpenMA connection"
    );
    {
        let mut active = shared.operation.lock().unwrap();
        ensure!(!*active, "Runner connection is already in progress");
        if shared.state.borrow()["enabled"] == true {
            return Ok(());
        }
        *active = true;
    }
    let epoch = shared.epoch.fetch_add(1, Ordering::SeqCst) + 1;
    shared.generation.send_replace(epoch);
    let mut cancelled = shared.generation.subscribe();
    let work = enable_inner(shared.clone(), connection, epoch, open_url);
    tokio::pin!(work);
    let result = tokio::select! {result=&mut work=>result,_=cancelled.changed()=>Err(anyhow!("Runner connection cancelled"))};
    *shared.operation.lock().unwrap() = false;
    if let Err(error) = &result {
        if shared.state.borrow()["status"] != "occupied" {
            shared.update(json!({"enabled":false,"hosting":null,"status":if shared.current(epoch){"error"}else{"disabled"},"message":error.to_string()}));
        }
        if let Some(bridge) = shared.bridge.lock().unwrap().take() {
            let _ = bridge.send(crate::runner_bridge::BridgeCommand::Stop);
        }
    }
    result
}
async fn enable_inner(
    shared: Arc<RunnerShared>,
    connection: OpenmaConnection,
    epoch: u64,
    open_url: OpenUrl,
) -> Result<()> {
    let daemon = daemon_running(&shared.options.bridge_directory);
    shared.check(epoch, &connection)?;
    let mut raw = read_json(&shared.options.bridge_directory.join("credentials.json"))?;
    if !raw.is_null() {
        ensure!(
            raw["serverUrl"].as_str().is_some_and(
                |s| openma_base_url(s).ok().as_deref() == Some(connection.base_url.as_str())
            ),
            "This runner is registered to another OpenMA server. Choose its server or a separate OMA profile."
        );
    }
    let credentials: RunnerCredentials;
    if raw["token"].as_str().is_some_and(|s| !s.is_empty())
        && raw["runtimeId"].as_str().is_some_and(|s| !s.is_empty())
    {
        let owned = shared
            .request(
                Method::GET,
                &format!("{}/v1/oma/runtimes", connection.base_url),
                &[
                    ("x-api-key", &connection.api_key),
                    ("x-active-tenant", &connection.workspace_id),
                ],
                None,
            )
            .await?;
        ensure!(
            owned["runtimes"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|r| r["id"] == raw["runtimeId"])),
            "This runner belongs to another account or its registration was revoked"
        );
        let bearer = format!("Bearer {}", raw["token"].as_str().unwrap());
        let identity = shared
            .request(
                Method::GET,
                &format!("{}/agents/runtime/me", connection.base_url),
                &[("authorization", &bearer)],
                None,
            )
            .await?;
        shared.check(epoch, &connection)?;
        let preliminary = RunnerCredentials {
            v: raw["v"].as_u64().unwrap_or(0) as u32,
            server_url: connection.base_url.clone(),
            token: raw["token"].as_str().unwrap().into(),
            machine_id: raw["machineId"].as_str().unwrap_or_default().into(),
            runtime_id: raw["runtimeId"].as_str().unwrap().into(),
            tenants: vec![],
        };
        verify_identity(&identity, &preliminary, &connection.workspace_id)?;
        if runtime_online(&identity) || daemon {
            *shared.owner.lock().unwrap() =
                Some(json!({"userId":connection.user_id,"baseUrl":connection.base_url}));
            shared.update(json!({"enabled":true,"hosting":"external","status":if runtime_online(&identity){"online"}else{"offline"},"runtimeId":preliminary.runtime_id,"machineId":identity["runtime"]["machine_id"],"message":null}));
            shared.observe(preliminary, connection.clone(), epoch);
            shared.check(epoch, &connection)?;
            shared.persist()?;
            return Ok(());
        }
        if raw["v"] != 2 {
            let runtime = raw["runtimeId"].as_str().unwrap();
            let refreshed = shared
                .request(
                    Method::POST,
                    &format!(
                        "{}/agents/runtime/{}/refresh",
                        connection.base_url,
                        encode(runtime)
                    ),
                    &[("authorization", &bearer)],
                    None,
                )
                .await?;
            raw["v"] = json!(2);
            raw["machineId"] = identity["runtime"]["machine_id"].clone();
            raw["tenants"] = json!(parse_tenants(&refreshed)?);
            shared.check(epoch, &connection)?;
            save_private(&shared.options.bridge_directory, "credentials.json", &raw)?;
        }
        credentials = serde_json::from_value(raw).context("Runner configuration is incomplete")?;
    } else {
        if daemon {
            shared.update(json!({"hosting":null,"status":"occupied","message":"An existing daemon could not be verified. Check its OpenMA profile and credentials before starting another host."}));
            bail!(
                "An existing daemon could not be verified. Check its OpenMA profile and credentials before starting another host."
            )
        }
        shared.update(json!({"status":"registering","message":null}));
        let (code, state) = if connection.auth_method.as_deref() == Some("api_key") {
            let state = uuid::Uuid::new_v4().to_string();
            let response = shared
                .request(
                    Method::POST,
                    &format!("{}/v1/oma/runtimes/connect-runtime", connection.base_url),
                    &[
                        ("x-api-key", &connection.api_key),
                        ("x-active-tenant", &connection.workspace_id),
                    ],
                    Some(&json!({"state":state})),
                )
                .await?;
            let code = response["code"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("OpenMA did not return a runner authorization code")?
                .to_string();
            (code, state)
        } else {
            let callback = browser_handoff(
                &connection.base_url,
                "/connect-runtime",
                "cb",
                Duration::from_secs(300),
                move |url| open_url(url),
            )
            .await?;
            let params: std::collections::HashMap<_, _> =
                callback.query_pairs().into_owned().collect();
            (
                params
                    .get("code")
                    .context("Runner authorization code missing")?
                    .clone(),
                params
                    .get("state")
                    .context("Runner authorization state missing")?
                    .clone(),
            )
        };
        shared.check(epoch, &connection)?;
        fs::create_dir_all(&shared.options.bridge_directory)?;
        private(&shared.options.bridge_directory, 0o700)?;
        let machine_file = shared.options.bridge_directory.join("machine-id");
        let machine = match fs::read_to_string(&machine_file) {
            Ok(value) => value.trim().to_string(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                use std::io::Write;
                let value = uuid::Uuid::new_v4().to_string();
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&machine_file)?;
                private(&machine_file, 0o600)?;
                file.write_all(value.as_bytes())?;
                value
            }
            Err(error) => return Err(error.into()),
        };
        let exchanged=shared.request(Method::POST,&format!("{}/agents/runtime/exchange",connection.base_url),&[],Some(&json!({"code":code,"state":state,"machine_id":machine,"hostname":hostname(),"os":platform(),"version":shared.options.version,"multi_tenant":true}))).await?;
        shared.check(epoch, &connection)?;
        let tenants = parse_tenants(&exchanged)?;
        let tenant = tenants
            .iter()
            .find(|t| t.id == connection.workspace_id && !t.agent_api_key.is_empty())
            .context("Runner authorization did not include the selected workspace")?;
        let token = exchanged["token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("Runner authorization did not include the selected workspace")?;
        let runtime = exchanged["runtime_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("Runner authorization did not include the selected workspace")?;
        let me = shared
            .request(
                Method::GET,
                &format!("{}/v1/oma/me", connection.base_url),
                &[("x-api-key", &tenant.agent_api_key)],
                None,
            )
            .await?;
        ensure!(
            me["user"]["id"] == connection.user_id && me["tenant"]["id"] == connection.workspace_id,
            "Runner authorization belongs to a different account"
        );
        credentials = RunnerCredentials {
            v: 2,
            server_url: connection.base_url.clone(),
            runtime_id: runtime.into(),
            token: token.into(),
            machine_id: machine,
            tenants,
        };
        shared.check(epoch, &connection)?;
        save_private(
            &shared.options.bridge_directory,
            "credentials.json",
            &serde_json::to_value(&credentials)?,
        )?;
    }
    shared.check(epoch, &connection)?;
    ensure!(
        !credentials.machine_id.is_empty()
            && !credentials.token.is_empty()
            && !credentials.runtime_id.is_empty(),
        "Runner configuration is incomplete"
    );
    *shared.owner.lock().unwrap() =
        Some(json!({"userId":connection.user_id,"baseUrl":connection.base_url}));
    shared.update(json!({"enabled":true,"hosting":"backchat","status":"connecting","runtimeId":credentials.runtime_id,"machineId":credentials.machine_id,"message":null}));
    crate::runner_bridge::start(shared.clone(), credentials, connection.clone(), epoch)?;
    shared.check(epoch, &connection)?;
    shared.persist()?;
    Ok(())
}
fn parse_tenants(value: &Value) -> Result<Vec<RunnerTenant>> {
    value["tenants"]
        .as_array()
        .context("Runner authorization did not include workspaces")?
        .iter()
        .map(|t| {
            Ok(RunnerTenant {
                id: t["id"]
                    .as_str()
                    .context("Runner workspace id missing")?
                    .into(),
                name: t["name"].as_str().unwrap_or_default().into(),
                agent_api_key: t["agent_api_key"]
                    .as_str()
                    .context("Runner workspace key missing")?
                    .into(),
            })
        })
        .collect()
}
pub fn runtime_online(identity: &Value) -> bool {
    identity["runtime"]["status"] == "online"
        && identity["runtime"]["last_heartbeat"]
            .as_f64()
            .is_some_and(|time| chrono::Utc::now().timestamp_millis() as f64 / 1000.0 - time < 90.0)
}
fn verify_identity(
    identity: &Value,
    credentials: &RunnerCredentials,
    workspace: &str,
) -> Result<()> {
    if identity["runtime"]["id"] != credentials.runtime_id
        || !identity["runtime"]["machine_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        || !credentials.machine_id.is_empty()
            && identity["runtime"]["machine_id"] != credentials.machine_id
    {
        return Err(AuthorizationError(
            "Runner machine identity does not match its saved credentials".into(),
        )
        .into());
    }
    if !identity["tenants"]
        .as_array()
        .is_some_and(|rows| rows.iter().any(|t| t["id"] == workspace))
    {
        return Err(AuthorizationError(
            "This workspace is not authorized for the runner. Refresh its authorization.".into(),
        )
        .into());
    }
    Ok(())
}
fn daemon_running(directory: &Path) -> bool {
    let pid = fs::read_to_string(directory.join("daemon.pid"))
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok());
    pid.is_some_and(|pid| {
        pid > 1 && pid != std::process::id() as i32 && unsafe { libc::kill(pid, 0) } == 0
    })
}
pub(crate) fn read_json(path: &Path) -> Result<Value> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|_| anyhow!("Could not read the runner configuration")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Value::Null),
        Err(_) => bail!("Could not read the runner configuration"),
    }
}
pub(crate) fn save_private(directory: &Path, name: &str, value: &Value) -> Result<()> {
    fs::create_dir_all(directory)?;
    private(directory, 0o700)?;
    let path = directory.join(name);
    let temp = directory.join(format!("{name}.tmp-{}", uuid::Uuid::new_v4()));
    fs::write(&temp, serde_json::to_vec(value)?)?;
    private(&temp, 0o600)?;
    fs::rename(temp, path)?;
    Ok(())
}
pub(crate) fn hostname() -> String {
    let mut bytes = [0u8; 256];
    unsafe {
        libc::gethostname(bytes.as_mut_ptr().cast(), bytes.len());
    }
    String::from_utf8_lossy(&bytes[..bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len())])
        .into_owned()
}
pub(crate) fn platform() -> String {
    format!(
        "{}/{}",
        if cfg!(target_os = "macos") {
            "darwin"
        } else {
            std::env::consts::OS
        },
        if cfg!(target_arch = "aarch64") {
            "arm64"
        } else if cfg!(target_arch = "x86_64") {
            "x64"
        } else {
            std::env::consts::ARCH
        }
    )
}
pub(crate) fn encode(input: &str) -> String {
    url::form_urlencoded::byte_serialize(input.as_bytes()).collect()
}
