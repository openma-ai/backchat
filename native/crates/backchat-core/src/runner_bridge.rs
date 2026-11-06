//! Native WebSocket relay using the existing ACP host and durable output receipts.
use crate::{
    acp::AgentCommand,
    openma_account::OpenmaConnection,
    openma_cloud::OpenmaCloud,
    runner::{RunnerCredentials, RunnerShared, encode, hostname, platform},
    runner_outbox::RunnerOutbox,
    runtime::{Command, Event, SessionOptions, StartSession},
    storage::{SessionInput, SessionStore},
};
use anyhow::{Context, Result, ensure};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
    time::Duration,
};
use tokio::sync::mpsc;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{Error as WebSocketError, Message, client::IntoClientRequest},
};
pub(crate) enum BridgeCommand {
    Runtime(Event),
    Reconnect,
    Stop,
}
struct Session {
    remote: String,
    tenant: String,
    agent: String,
    local: String,
    native: Option<String>,
    accepted_prompts: HashSet<String>,
    active: Option<String>,
    ready: bool,
    disposing: bool,
    pending: VecDeque<Value>,
}
struct Permission {
    key: String,
    turn: String,
    request: Value,
    options: HashSet<String>,
    output: Value,
}
struct Bridge {
    shared: Arc<RunnerShared>,
    credentials: RunnerCredentials,
    connection: OpenmaConnection,
    epoch: u64,
    outbox: RunnerOutbox,
    sessions: HashMap<String, Session>,
    local: HashMap<String, String>,
    permissions: HashMap<String, Permission>,
    answered: HashMap<String, (String, String)>,
    durable: Option<bool>,
    hosted_online: bool,
    socket: Option<WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>>,
}
pub fn websocket_url(server: &str) -> Result<String> {
    let mut url = url::Url::parse(&crate::openma_account::openma_base_url(server)?)?;
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url.set_scheme(scheme)
        .map_err(|_| anyhow::anyhow!("Invalid runner WebSocket server"))?;
    url.set_path(&format!(
        "{}/agents/runtime/_attach",
        url.path().trim_end_matches('/')
    ));
    Ok(url.into())
}
pub(crate) fn start(
    shared: Arc<RunnerShared>,
    credentials: RunnerCredentials,
    connection: OpenmaConnection,
    epoch: u64,
) -> Result<()> {
    let scope = json!([
        connection.base_url,
        connection.user_id,
        credentials.runtime_id
    ])
    .to_string();
    let outbox = RunnerOutbox::open(&shared.options.directory.join("runner-outbox.db"), scope)?;
    let (tx, rx) = mpsc::unbounded_channel();
    *shared.bridge.lock().unwrap() = Some(tx);
    tokio::spawn(async move {
        let mut bridge = Bridge {
            shared: shared.clone(),
            credentials,
            connection,
            epoch,
            outbox,
            sessions: HashMap::new(),
            local: HashMap::new(),
            permissions: HashMap::new(),
            answered: HashMap::new(),
            durable: None,
            hosted_online: false,
            socket: None,
        };
        if let Err(error) = bridge.run(rx).await {
            if shared.current(epoch) {
                shared.update(json!({"enabled":false,"hosting":null,"status":"error","message":error.to_string()}));
            }
        }
        bridge.cancel_all();
    });
    Ok(())
}
impl Bridge {
    async fn run(&mut self, mut controls: mpsc::UnboundedReceiver<BridgeCommand>) -> Result<()> {
        let mut backoff = Duration::from_secs(1);
        let mut generation = self.shared.generation.subscribe();
        loop {
            if !self.shared.current(self.epoch) {
                break;
            }
            self.shared.update(json!({"status":"connecting"}));
            let url = websocket_url(&self.credentials.server_url)?;
            let mut request = url.into_client_request()?;
            request.headers_mut().insert(
                "Authorization",
                format!("Bearer {}", self.credentials.token).parse()?,
            );
            let connecting = tokio::time::timeout(
                Duration::from_secs(75),
                tokio_tungstenite::connect_async(request),
            );
            tokio::pin!(connecting);
            let connection = loop {
                tokio::select! {connection=&mut connecting=>break connection,_=generation.changed()=>return Ok(()),control=controls.recv()=>match control{Some(BridgeCommand::Runtime(event))=>self.runtime_event(event).await?,Some(BridgeCommand::Stop)|None=>return Ok(()),Some(BridgeCommand::Reconnect)=>{}}}
            };
            match connection {
                Ok(Ok((socket, _))) => {
                    self.socket = Some(socket);
                    self.durable = None;
                    let agents = (self.shared.options.detect_agents)()
                        .into_iter()
                        .filter(|a| a.installed && a.enabled)
                        .map(|a| json!({"id":a.id,"binary":a.command}))
                        .collect::<Vec<_>>();
                    self.send_wire(&json!({"type":"hello","machine_id":self.credentials.machine_id,"hostname":hostname(),"os":platform(),"version":self.shared.options.version,"agents":agents,"local_skills":{},"capabilities":["durable_session_events_v1"]})).await?;
                    let mut last_pong = tokio::time::Instant::now();
                    let mut heartbeat = tokio::time::interval(Duration::from_secs(25));
                    heartbeat.tick().await;
                    loop {
                        if self.socket.is_none() {
                            break;
                        }
                        let socket = self.socket.as_mut().context("Runner socket missing")?;
                        tokio::select! {
                         _=generation.changed()=>return Ok(()),
                         control=controls.recv()=>match control{Some(BridgeCommand::Runtime(event))=>self.runtime_event(event).await?,Some(BridgeCommand::Stop)|None=>return Ok(()),Some(BridgeCommand::Reconnect)=>break},
                         _=heartbeat.tick()=>{if last_pong.elapsed()>=Duration::from_secs(75){break}if self.send_wire(&json!({"type":"ping"})).await.is_err(){break}},
                         message=socket.next()=>{match message{Some(Ok(Message::Text(text)))=>{let Ok(value)=serde_json::from_str::<Value>(&text)else{continue};if !value.is_object(){continue}if value["type"]=="pong"{last_pong=tokio::time::Instant::now();continue}if value["type"]=="welcome"{backoff=Duration::from_secs(1);self.hosted_online=true;self.shared.update(json!({"status":"online","message":null}));}self.message(value).await?;},Some(Ok(Message::Ping(data)))=>{if self.socket.as_mut().unwrap().send(Message::Pong(data)).await.is_err(){break}},Some(Ok(Message::Close(_)))|Some(Err(_))|None=>break,_=>{}}}
                        }
                    }
                    self.socket = None;
                }
                Ok(Err(WebSocketError::Http(response))) if response.status().as_u16() == 409 => {
                    if !self.hosted_online {
                        self.shared.update(json!({"enabled":true,"hosting":"external","status":"connecting","message":null}));
                        self.shared.observe(
                            self.credentials.clone(),
                            self.connection.clone(),
                            self.epoch,
                        );
                    } else {
                        self.shared
                            .update(json!({"enabled":false,"hosting":null,"status":"occupied"}));
                    }
                    return Ok(());
                }
                Ok(Err(WebSocketError::Http(response)))
                    if [401, 403, 404].contains(&response.status().as_u16()) =>
                {
                    self.shared
                        .update(json!({"enabled":false,"hosting":null,"status":"expired"}));
                    return Ok(());
                }
                _ => {}
            }
            if !self.shared.current(self.epoch) {
                break;
            }
            self.shared.update(json!({"status":"offline"}));
            let delay = tokio::time::sleep(backoff);
            tokio::pin!(delay);
            backoff = (backoff * 2).min(Duration::from_secs(60));
            loop {
                tokio::select! {_=&mut delay=>break,_=generation.changed()=>return Ok(()),control=controls.recv()=>match control{Some(BridgeCommand::Runtime(event))=>self.runtime_event(event).await?,Some(BridgeCommand::Stop)|None=>return Ok(()),Some(BridgeCommand::Reconnect)=>break}}
            }
        }
        Ok(())
    }
    async fn send_wire(&mut self, value: &Value) -> Result<bool> {
        let Some(socket) = self.socket.as_mut() else {
            return Ok(false);
        };
        let sent = socket
            .send(Message::Text(serde_json::to_string(value)?.into()))
            .await
            .is_ok();
        if !sent {
            self.socket = None;
        }
        Ok(sent)
    }
    async fn transmit(&mut self, value: &Value) -> Result<()> {
        let Some(durable) = self.durable else {
            return Ok(());
        };
        if !self
            .credentials
            .tenants
            .iter()
            .any(|t| value["tenant_id"] == t.id)
        {
            return Ok(());
        }
        let mut payload = value.clone();
        if !durable {
            payload
                .as_object_mut()
                .context("Invalid runner output")?
                .remove("delivery");
        }
        match self.send_wire(&payload).await {
            Ok(true) if !durable => self.outbox.acknowledge(value, true)?,
            Ok(_) => {}
            Err(_) => {
                self.socket = None;
            }
        }
        Ok(())
    }
    async fn output(&mut self, value: Value) -> Result<Value> {
        let stored = self.outbox.append(&value)?;
        self.transmit(&stored).await?;
        Ok(stored)
    }
    async fn error(
        &mut self,
        remote: &str,
        tenant: &str,
        message: &str,
        turn: Option<&str>,
    ) -> Result<()> {
        let mut value = json!({"type":"session.error","session_id":remote,"tenant_id":tenant,"message":message});
        if let Some(turn) = turn {
            value["turn_id"] = json!(turn)
        }
        self.output(value).await?;
        Ok(())
    }
    async fn message(&mut self, value: Value) -> Result<()> {
        let kind = value["type"].as_str().unwrap_or_default();
        if kind == "welcome" {
            if self.durable.is_none() {
                self.durable = Some(
                    value["capabilities"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|v| v == "durable_session_events_v1")),
                );
                for output in self.outbox.pending()? {
                    self.transmit(&output).await?;
                }
                for local in self.local.keys() {
                    self.shared.options.runtime.send(Command::Snapshot {
                        local_id: local.clone(),
                    })?;
                }
                for output in self
                    .permissions
                    .values()
                    .map(|p| p.output.clone())
                    .collect::<Vec<_>>()
                {
                    self.transmit(&output).await?;
                }
            }
            return Ok(());
        }
        if kind == "session.ack" {
            if self.durable == Some(true) {
                self.outbox.acknowledge(&value, false)?;
            }
            return Ok(());
        }
        if kind == "session.response" {
            return self.permission_response(value).await;
        }
        let Some(remote) = value["session_id"].as_str().filter(|s| !s.is_empty()) else {
            return Ok(());
        };
        let tenant = value["tenant_id"].as_str().unwrap_or_default();
        let key = json!([tenant, remote]).to_string();
        if !matches!(
            kind,
            "session.start" | "session.prompt" | "session.cancel" | "session.dispose"
        ) {
            return Ok(());
        }
        if kind == "session.start" && !value["agent_id"].as_str().is_some_and(|s| !s.is_empty()) {
            return Ok(());
        }
        if matches!(kind, "session.prompt" | "session.cancel")
            && !value["turn_id"].as_str().is_some_and(|s| !s.is_empty())
        {
            return Ok(());
        }
        if kind == "session.prompt" && !value["text"].is_string() {
            return Ok(());
        }
        if !self.credentials.tenants.iter().any(|t| t.id == tenant)
            || (kind != "session.start" && !self.sessions.contains_key(&key))
        {
            let _=self.send_wire(&json!({"type":"session.error","session_id":remote,"tenant_id":tenant,"message":"Session workspace is not authorized for this runner"})).await;
            return Ok(());
        }
        if kind == "session.start" {
            if let Some(session) = self.sessions.get(&key) {
                if value["agent_id"] != session.agent {
                    self.error(
                        remote,
                        tenant,
                        "A task's execution agent cannot change",
                        None,
                    )
                    .await?;
                } else if session.ready {
                    self.shared.options.runtime.send(Command::Snapshot {
                        local_id: session.local.clone(),
                    })?;
                }
                return Ok(());
            }
            if let Err(error) = self.start_session(&key, &value).await {
                self.error(remote, tenant, &error.to_string(), None).await?;
                self.forget(&key);
            }
            return Ok(());
        }
        let session = self.sessions.get_mut(&key).unwrap();
        if !session.ready {
            session.pending.push_back(value);
            return Ok(());
        }
        self.execute(&key, &value)
    }
    async fn start_session(&mut self, key: &str, value: &Value) -> Result<()> {
        let remote = value["session_id"].as_str().unwrap();
        let tenant = value["tenant_id"].as_str().unwrap_or_default();
        let agent_id = value["agent_id"].as_str().unwrap();
        let tenant_key = self
            .credentials
            .tenants
            .iter()
            .find(|t| t.id == tenant)
            .context("Session workspace is not authorized for this runner")?
            .agent_api_key
            .clone();
        let mut connection = self.connection.clone();
        connection.workspace_id = tenant.into();
        connection.api_key = tenant_key;
        let scope = connection.scope();
        let shared = self.shared.clone();
        let client=OpenmaCloud::new(connection)?.on_unauthorized(Arc::new(move||{shared.stop();shared.update(json!({"status":"expired","message":"Refresh this runner's workspace authorization"}));}));
        let session = client
            .request_json(
                reqwest::Method::GET,
                &format!("/v1/sessions/{}?beta=true", encode(remote)),
                &[],
                None,
            )
            .await?;
        ensure!(
            session["id"] == remote
                && session["environment_id"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty()),
            "OpenMA task environment is unavailable"
        );
        ensure!(
            self.shared.current(self.epoch),
            "Runner connection cancelled"
        );
        let current = self.shared.options.account.connection(None)?;
        ensure!(
            current.user_id == self.connection.user_id
                && current.base_url == self.connection.base_url,
            "OpenMA account changed"
        );
        let bound = self.shared.options.bindings.resolve_runner_session(
            &scope,
            &self.credentials.runtime_id,
            session["environment_id"].as_str().unwrap(),
            remote,
            agent_id,
        )?;
        ensure!(
            !bound.local_session_id.is_empty()
                && bound.local_session_id != remote
                && !self.local.contains_key(&bound.local_session_id),
            "Runner task needs a distinct scoped execution session"
        );
        let agent = (self.shared.options.detect_agents)()
            .into_iter()
            .find(|agent| agent.id == agent_id && agent.installed && agent.enabled)
            .context("Runner execution agent is not installed or enabled")?;
        let store = SessionStore::open(&self.shared.options.session_store_path)?;
        store.upsert_session(&SessionInput {
            id: bound.local_session_id.clone(),
            agent_id: agent_id.into(),
            cwd: bound.workspace.cwd.clone(),
            project_id: Some(bound.workspace.project_id.clone()),
            additional_directories: Some(bound.workspace.additional_directories.clone()),
            ..Default::default()
        })?;
        self.shared
            .owned
            .lock()
            .unwrap()
            .insert(bound.local_session_id.clone());
        self.local
            .insert(bound.local_session_id.clone(), key.into());
        self.sessions.insert(
            key.into(),
            Session {
                remote: remote.into(),
                tenant: tenant.into(),
                agent: agent_id.into(),
                local: bound.local_session_id.clone(),
                native: None,
                accepted_prompts: HashSet::new(),
                active: None,
                ready: false,
                disposing: false,
                pending: VecDeque::new(),
            },
        );
        let _ = self.shared.bound.send(bound.clone());
        let root = self
            .shared
            .options
            .session_store_path
            .parent()
            .context("Session store directory missing")?;
        let mut environment = crate::installer::SetupService::new(root.to_path_buf()).spawn_env();
        environment.extend(agent.env);
        self.shared.options.runtime.send(Command::StartConfigured {
            start: StartSession {
                local_id: bound.local_session_id,
                agent: AgentCommand {
                    program: agent.command,
                    args: agent.args,
                    env: environment,
                },
                cwd: bound.workspace.cwd.into(),
                acp_session_id: value["resume"]["acp_session_id"].as_str().map(String::from),
                mcp_servers: vec![],
            },
            options: SessionOptions {
                agent_id: Some(agent_id.into()),
                additional_directories: bound
                    .workspace
                    .additional_directories
                    .into_iter()
                    .map(Into::into)
                    .collect(),
                ..Default::default()
            },
        })?;
        Ok(())
    }
    fn execute(&mut self, key: &str, value: &Value) -> Result<()> {
        let session = self
            .sessions
            .get_mut(key)
            .context("Runner session disappeared")?;
        let local_id = session.local.clone();
        match value["type"].as_str() {
            Some("session.prompt") => {
                let turn = value["turn_id"].as_str().unwrap();
                if session.accepted_prompts.insert(turn.into()) {
                    persist_remote_prompt(
                        &self.shared.options.session_store_path,
                        &local_id,
                        turn,
                        value["text"].as_str().unwrap_or_default(),
                    )?;
                }
                if session.active.is_none() {
                    session.active = Some(turn.into());
                }
                self.shared.options.runtime.send(Command::Prompt {
                    local_id,
                    turn_id: turn.into(),
                    prompt: vec![json!({"type":"text","text":value["text"]})],
                })?;
            }
            Some("session.cancel") => {
                if session.active.as_deref() == value["turn_id"].as_str() {
                    self.shared
                        .options
                        .runtime
                        .send(Command::Cancel { local_id })?;
                } else {
                    self.shared.options.runtime.send(Command::RemoveQueued {
                        local_id,
                        turn_id: value["turn_id"].as_str().unwrap().into(),
                    })?;
                }
            }
            Some("session.dispose") => {
                session.disposing = true;
                self.shared
                    .options
                    .runtime
                    .send(Command::Close { local_id })?;
            }
            _ => {}
        }
        Ok(())
    }
    async fn runtime_event(&mut self, event: Event) -> Result<()> {
        let Some(local) = event.local_id() else {
            return Ok(());
        };
        let Some(key) = self.local.get(local).cloned() else {
            return Ok(());
        };
        let Some(session) = self.sessions.get_mut(&key) else {
            return Ok(());
        };
        let remote = session.remote.clone();
        let tenant = session.tenant.clone();
        match event {
            Event::SessionReady { session_id, .. } => {
                session.native = Some(session_id.clone());
                session.ready = true;
                let pending = std::mem::take(&mut session.pending);
                self.output(json!({"type":"session.ready","session_id":remote,"tenant_id":tenant,"acp_session_id":session_id})).await?;
                for command in pending {
                    self.execute(&key, &command)?;
                }
            }
            Event::SnapshotState { active_turn_id, .. } => session.active = active_turn_id,
            Event::TurnStarted { turn_id, .. } => session.active = Some(turn_id),
            Event::Update {
                turn_id, params, ..
            } => {
                let mut output = json!({"type":"session.event","session_id":remote,"tenant_id":tenant,"event":params});
                if let Some(turn) = turn_id {
                    output["turn_id"] = json!(turn)
                }
                self.output(output).await?;
            }
            Event::TurnComplete {
                turn_id, result, ..
            } => {
                if session.active.as_deref() != Some(&turn_id) {
                    return Ok(());
                }
                session.active = None;
                if result["stopReason"].is_string() {
                    self.output(json!({"type":"session.event","session_id":remote,"tenant_id":tenant,"turn_id":turn_id,"event":{"type":"promptComplete","response":result}})).await?;
                }
                self.output(json!({"type":"session.complete","session_id":remote,"tenant_id":tenant,"turn_id":turn_id})).await?;
            }
            Event::Error { turn_id, error, .. } => {
                if turn_id.is_some() && session.active.is_some() && turn_id != session.active {
                    return Ok(());
                }
                session.active = None;
                let startup = !session.ready;
                self.error(
                    &remote,
                    &tenant,
                    error["message"].as_str().unwrap_or("Runner session failed"),
                    turn_id.as_deref(),
                )
                .await?;
                if startup {
                    self.forget(&key);
                }
            }
            Event::Exited { .. } => {
                if session.disposing {
                    self.output(
                        json!({"type":"session.disposed","session_id":remote,"tenant_id":tenant}),
                    )
                    .await?;
                    self.forget(&key);
                } else {
                    self.error(&remote, &tenant, "Agent session exited", None)
                        .await?;
                }
            }
            Event::Request {
                local_id,
                request_id,
                method,
                params,
            } if method == "session/request_permission" => {
                if let Some(previous) = self
                    .permissions
                    .values()
                    .find(|permission| permission.key == key && permission.request == request_id)
                    .map(|permission| permission.output.clone())
                {
                    self.transmit(&previous).await?;
                    return Ok(());
                }

                let Some(turn) = session.active.clone() else {
                    self.shared.options.runtime.send(Command::Reply {
                        local_id,
                        request_id,
                        result: json!({"outcome":{"outcome":"cancelled"}}),
                    })?;
                    return Ok(());
                };
                let options = params["options"]
                    .as_array()
                    .filter(|a| !a.is_empty() && a.iter().all(|o| o["optionId"].is_string()))
                    .map(|a| {
                        a.iter()
                            .filter_map(|o| o["optionId"].as_str().map(String::from))
                            .collect::<HashSet<_>>()
                    });
                let Some(options) = options else {
                    self.shared.options.runtime.send(Command::Reply {
                        local_id,
                        request_id,
                        result: json!({"outcome":{"outcome":"cancelled"}}),
                    })?;
                    return Ok(());
                };
                let id = format!("runner-action-{}", uuid::Uuid::new_v4());
                let output=self.output(json!({"type":"session.event","session_id":remote,"tenant_id":tenant,"turn_id":turn,"event":{"type":"client.request","request_id":id,"method":method,"params":params}})).await?;
                self.permissions.insert(
                    id,
                    Permission {
                        key,
                        turn,
                        request: request_id,
                        options,
                        output,
                    },
                );
            }
            Event::RequestResolved { request_id, .. } => {
                self.permissions
                    .retain(|_, p| p.key != key || p.request != request_id);
            }
            _ => {}
        }
        Ok(())
    }
    async fn permission_response(&mut self, value: Value) -> Result<()> {
        let (Some(id), Some(remote), Some(tenant), Some(turn)) = (
            value["request_id"].as_str(),
            value["session_id"].as_str(),
            value["tenant_id"].as_str(),
            value["turn_id"].as_str(),
        ) else {
            return Ok(());
        };
        let key = json!([tenant, remote]).to_string();
        if let Some(permission) = self.permissions.get(id) {
            if permission.key != key || permission.turn != turn {
                return Ok(());
            }
            let response = &value["response"];
            let outcome = &response["outcome"];
            if outcome["outcome"] != "cancelled"
                && !(outcome["outcome"] == "selected"
                    && outcome["optionId"]
                        .as_str()
                        .is_some_and(|id| permission.options.contains(id)))
            {
                return Ok(());
            }
            let permission = self.permissions.remove(id).unwrap();
            let local = self
                .sessions
                .get(&key)
                .context("Permission session disappeared")?
                .local
                .clone();
            self.shared.options.runtime.send(Command::Reply {
                local_id: local,
                request_id: permission.request,
                result: response.clone(),
            })?;
            self.answered.insert(id.into(), (key.clone(), turn.into()));
        } else if !self
            .answered
            .get(id)
            .is_some_and(|(k, t)| k == &key && t == turn)
        {
            return Ok(());
        }
        self.output(json!({"type":"session.event","session_id":remote,"tenant_id":tenant,"turn_id":turn,"event":{"type":"client.response","request_id":id}})).await?;
        Ok(())
    }
    fn forget(&mut self, key: &str) {
        if let Some(session) = self.sessions.remove(key) {
            self.cancel_for(&session.local);
            self.local.remove(&session.local);
            self.shared.owned.lock().unwrap().remove(&session.local);
            self.answered.retain(|_, (session, _)| session != key);
        }
    }
    fn cancel_for(&mut self, local: &str) {
        let ids: Vec<_> = self
            .permissions
            .iter()
            .filter(|(_, p)| {
                self.sessions.get(&p.key).is_some_and(|s| s.local == local)
                    || self.local.get(local).is_some_and(|key| key == &p.key)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(permission) = self.permissions.remove(&id) {
                let _ = self.shared.options.runtime.send(Command::Reply {
                    local_id: local.into(),
                    request_id: permission.request,
                    result: json!({"outcome":{"outcome":"cancelled"}}),
                });
            }
        }
    }
    fn cancel_all(&mut self) {
        for local in self.local.keys().cloned().collect::<Vec<_>>() {
            self.cancel_for(&local)
        }
    }
}

fn persist_remote_prompt(
    path: &std::path::Path,
    local: &str,
    turn: &str,
    text: &str,
) -> Result<()> {
    let store = SessionStore::open(path)?;
    let data = json!({"text":text,"client_id":turn});
    let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let canonical = crate::protocol::create_openma_event(&json!({
        "event_id":format!("user-message:{local}:{turn}"), "type":"user.message",
        "session_id":local,"turn_id":turn,"source":{"kind":"user"},"occurred_at":at,
        "data":{"text":text,"client_id":turn,"input_kind":"prompt"},
        "raw":{"kind":"raw","source":"transport","event_type":"user_prompt","payload":data,"received_at":at,"reason":"unknown"}
    }))?;
    store.append_event(local, "user_prompt", &data)?;
    store.append_event(local, "openma_event", &canonical)?;
    let first = text
        .trim()
        .split('\n')
        .next()
        .unwrap_or_default()
        .trim_end_matches('\r');
    let units: Vec<u16> = first.encode_utf16().collect();
    let title = if units.len() <= 40 {
        first.to_string()
    } else {
        format!("{}…", String::from_utf16_lossy(&units[..39]).trim_end())
    };
    store.set_session_title_if_empty(local, &title)?;
    Ok(())
}
