//! Native session actor, replacing packages/acp and main/session-manager transport.
//! ACP prompt responses alone close turns (turn-lifecycle-and-state.md I1/I5).
//! Requests, updates and `_meta` remain lossless JSON for deterministic storage/replay.
use crate::acp::{
    AgentCommand, Connection, ForkPoint, ForkSupport, WireEvent, fork_request_meta,
    initialized_fork_support, rpc_error,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncReadExt,
    sync::{mpsc as async_mpsc, watch},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartSession {
    pub local_id: String,
    pub agent: AgentCommand,
    pub cwd: PathBuf,
    pub acp_session_id: Option<String>,
    pub mcp_servers: Vec<Value>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionPolicy {
    Ask,
    AutoRead,
    AutoEdit,
    AutoAll,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionOptions {
    pub agent_id: Option<String>,
    #[serde(default)]
    pub additional_directories: Vec<PathBuf>,
    #[serde(default)]
    pub request_meta: Value,
    pub fork_from_session_id: Option<String>,
    pub fork_point: Option<ForkPoint>,
    pub permission_policy: Option<PermissionPolicy>,
    /// Composer fallback policy used by Cursor edit gate; ACP asks are answered by UI.
    pub permission_mode: Option<String>,
}

/// Authoritative process-owned state, returned to exactly one caller. It does
/// not replay events or start a session when inspecting persisted history.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeStatus {
    pub ready: bool,
    pub active_turn_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartMode { Now, AfterTurn }
pub type RestartReply = mpsc::Sender<std::result::Result<Value, Value>>;
pub type LogoutReply = mpsc::Sender<std::result::Result<bool, Value>>;

#[derive(Debug, Clone)]
pub enum Command {
    Start(StartSession),
    StartConfigured {
        start: StartSession,
        options: SessionOptions,
    },
    Restart {
        start: StartSession,
        options: SessionOptions,
        mode: RestartMode,
        reply: RestartReply,
    },
    Snapshot {
        local_id: String,
    },
    InspectStatus {
        local_id: String,
        reply: mpsc::Sender<RuntimeStatus>,
    },
    /// A process-owned version/status snapshot; never starts or resumes a session.
    InspectRuntimeVersion {
        local_id: String,
        reply: mpsc::Sender<Option<Value>>,
    },
    SetPermissionPolicy {
        local_id: String,
        policy: PermissionPolicy,
    },
    Prompt {
        local_id: String,
        turn_id: String,
        prompt: Vec<Value>,
    },
    Steer {
        local_id: String,
        turn_id: String,
        prompt: Vec<Value>,
    },
    SteerQueued {
        local_id: String,
        turn_id: String,
    },
    UpdateQueued {
        local_id: String,
        turn_id: String,
        prompt: Vec<Value>,
    },
    ClearQueued {
        local_id: String,
    },
    ForkAtMessage {
        local_id: String,
        cwd: PathBuf,
        point: ForkPoint,
    },
    Cancel {
        local_id: String,
    },
    CancelTurn {
        local_id: String,
        turn_id: String,
    },
    SetConfig {
        local_id: String,
        config_id: String,
        value: Value,
    },
    SetMode {
        local_id: String,
        mode_id: String,
    },
    Logout {
        local_id: String,
        reply: LogoutReply,
    },
    Authenticate {
        local_id: String,
        method_id: String,
    },
    Reply {
        local_id: String,
        request_id: Value,
        result: Value,
    },
    Fork {
        local_id: String,
        cwd: PathBuf,
        message_id: Option<String>,
    },
    Call {
        local_id: String,
        method: String,
        params: Value,
    },
    RemoveQueued {
        local_id: String,
        turn_id: String,
    },
    MoveQueued {
        local_id: String,
        turn_id: String,
        index: usize,
    },
    /// User-facing End session; preserves the pinned manager close contract.
    EndSession {
        local_id: String,
    },
    StopForRemoval {
        local_id: String,
        reply: mpsc::Sender<()>,
    },
    Close {
        local_id: String,
    },
    Shutdown,
}
impl Command {
    fn local_id(&self) -> Option<&str> {
        match self {
            Self::Start(s) | Self::StartConfigured { start: s, .. } | Self::Restart { start: s, .. } => Some(&s.local_id),
            Self::Prompt { local_id, .. }
            | Self::Cancel { local_id }
            | Self::CancelTurn { local_id, .. }
            | Self::SetConfig { local_id, .. }
            | Self::SetMode { local_id, .. }
            | Self::Authenticate { local_id, .. }
            | Self::Logout { local_id, .. }
            | Self::Reply { local_id, .. }
            | Self::Fork { local_id, .. }
            | Self::Call { local_id, .. }
            | Self::RemoveQueued { local_id, .. }
            | Self::MoveQueued { local_id, .. }
            | Self::EndSession { local_id }
            | Self::Close { local_id }
            | Self::StopForRemoval { local_id, .. }
            | Self::Steer { local_id, .. }
            | Self::SteerQueued { local_id, .. }
            | Self::UpdateQueued { local_id, .. }
            | Self::ClearQueued { local_id }
            | Self::ForkAtMessage { local_id, .. }
            | Self::Snapshot { local_id }
            | Self::InspectStatus { local_id, .. }
            | Self::InspectRuntimeVersion { local_id, .. }
            | Self::SetPermissionPolicy { local_id, .. } => Some(local_id),
            Self::Shutdown => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Initialized {
        local_id: String,
        response: Value,
    },
    SessionReady {
        local_id: String,
        session_id: String,
        response: Value,
    },
    SnapshotState {
        local_id: String,
        active_turn_id: Option<String>,
        active_prompt: Option<Vec<Value>>,
        queued: Vec<(String, Vec<Value>)>,
        ready: bool,
    },
    Update {
        local_id: String,
        turn_id: Option<String>,
        params: Value,
        /// Host-authored canonical input. Agent JSON cannot populate this field.
        #[serde(skip)]
        trusted_canonical: Option<Value>,
    },
    TurnStarted {
        local_id: String,
        turn_id: String,
        prompt: Vec<Value>,
    },
    PromptQueued {
        local_id: String,
        turn_id: String,
        prompt: Vec<Value>,
    },
    QueueChanged {
        local_id: String,
        turn_ids: Vec<String>,
    },
    Steering {
        local_id: String,
        turn_id: String,
        active_turn_id: Option<String>,
        prompt: Vec<Value>,
        outcome: String,
        degraded: bool,
        error: Option<Value>,
        #[serde(default)]
        canonical: Option<Value>,
    },
    TurnComplete {
        local_id: String,
        turn_id: String,
        result: Value,
    },
    CancelRequested {
        local_id: String,
        turn_id: Option<String>,
    },
    Request {
        local_id: String,
        request_id: Value,
        method: String,
        params: Value,
    },
    RequestResolved {
        local_id: String,
        request_id: Value,
    },
    PermissionDecision {
        local_id: String,
        tool_call_id: String,
        decision: Value,
    },
    Response {
        local_id: String,
        method: String,
        result: Value,
    },
    Error {
        local_id: String,
        turn_id: Option<String>,
        error: Value,
    },
    Exited {
        local_id: String,
        code: Option<i32>,
    },
    Stderr {
        local_id: String,
        text: String,
    },
    BackgroundProcess {
        local_id: String,
        turn_id: Option<String>,
        message: Value,
        canonical: Option<Value>,
    },
    TerminalOutput {
        local_id: String,
        terminal_id: String,
        output: String,
    },
    TerminalExited {
        local_id: String,
        terminal_id: String,
        status: Value,
    },
}

impl Event {
    pub fn local_id(&self) -> Option<&str> {
        match self {
            Self::Initialized { local_id, .. }
            | Self::SessionReady { local_id, .. }
            | Self::SnapshotState { local_id, .. }
            | Self::Update { local_id, .. }
            | Self::TurnStarted { local_id, .. }
            | Self::PromptQueued { local_id, .. }
            | Self::QueueChanged { local_id, .. }
            | Self::Steering { local_id, .. }
            | Self::TurnComplete { local_id, .. }
            | Self::CancelRequested { local_id, .. }
            | Self::Request { local_id, .. }
            | Self::PermissionDecision { local_id, .. }
            | Self::RequestResolved { local_id, .. }
            | Self::Response { local_id, .. }
            | Self::Error { local_id, .. }
            | Self::Exited { local_id, .. }
            | Self::Stderr { local_id, .. }
            | Self::BackgroundProcess { local_id, .. }
            | Self::TerminalOutput { local_id, .. }
            | Self::TerminalExited { local_id, .. } => Some(local_id),
        }
    }
}
#[derive(Clone, Default)]
struct EventSink {
    finished: Arc<(Mutex<bool>, std::sync::Condvar)>,
    active_processes: Arc<Mutex<HashMap<String, usize>>>,
    telemetry: Arc<Mutex<Option<Arc<crate::telemetry::Telemetry>>>>,
    listeners: Arc<Mutex<Vec<EventListener>>>,
    dispatcher: Arc<Mutex<Option<mpsc::Sender<StoreMessage>>>>,
    browser: Arc<
        Mutex<
            Option<(
                PathBuf,
                crate::browser_harness::BrowserHarness,
                crate::browser_plugin::BrowserPlugin,
            )>,
        >,
    >,
}
enum StoreMessage {
    Flush(mpsc::Sender<()>),
    Event(Event),
    PromptMetadata {
        session: String,
        turn: String,
        data: Value,
    },
}
enum EventListener {
    Window(mpsc::Sender<Event>),
    Service(async_mpsc::UnboundedSender<Event>),
}
impl EventSink {
    fn attach_browser(&self, start: &mut StartSession, options: &mut SessionOptions) {
        let configured = self.browser.lock().unwrap().clone();
        let Some((root, browser, plugin)) = configured else {
            return;
        };
        if options.permission_mode.is_none() {
            options.permission_mode =
                crate::settings::SettingsStore::open(&root)
                    .ok()
                    .and_then(|s| {
                        s.snapshot()["default"]["permission_mode"]
                            .as_str()
                            .map(str::to_string)
                    });
        }
        let enabled = crate::settings::SettingsStore::open(&root)
            .map(|s| s.snapshot()["browser"]["enabled"] != false)
            .unwrap_or(true);
        start.mcp_servers.retain(|server| {
            server["id"] != "backchat-browser" && server["id"] != "backchat-browser-plugin"
        });
        if enabled {
            start.mcp_servers.push(browser.descriptor(&start.local_id));
            start.mcp_servers.push(plugin.descriptor());
        }
    }

    fn window(&self) -> mpsc::Receiver<Event> {
        let (tx, rx) = mpsc::channel();
        self.listeners
            .lock()
            .unwrap()
            .push(EventListener::Window(tx));
        rx
    }
    fn service(&self) -> async_mpsc::UnboundedReceiver<Event> {
        let (tx, rx) = async_mpsc::unbounded_channel();
        self.listeners
            .lock()
            .unwrap()
            .push(EventListener::Service(tx));
        rx
    }
    fn send(&self, event: Event) -> std::result::Result<(), ()> {
        if let Some(t) = self.telemetry.lock().unwrap().as_ref() {
            t.runtime_event(&event);
        }
        if let Some(dispatcher) = self.dispatcher.lock().unwrap().as_ref() {
            return dispatcher.send(StoreMessage::Event(event)).map_err(|_| ());
        }
        publish_event(&self.listeners, event);
        Ok(())
    }
    fn persist(&self, root: &std::path::Path) -> Result<()> {
        *self.telemetry.lock().unwrap() = Some(crate::telemetry::Telemetry::shared(
            root,
            env!("CARGO_PKG_VERSION"),
        ));
        let path = root.join("sessions.db");
        let (events, receiver) = mpsc::channel::<StoreMessage>();
        let (ready, result) = mpsc::sync_channel(1);
        let listeners = self.listeners.clone();
        std::thread::Builder::new()
            .name("backchat-event-store".into())
            .spawn(move || {
                let store = match crate::storage::SessionStore::open(path) {
                    Ok(store) => {
                        let _ = ready.send(Ok(()));
                        store
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                let mut enricher = crate::product_events::enricher::EventEnricher::default();
                let mut artifacts = crate::session_artifacts::ArtifactIndex::default();
                let mut prompts = HashMap::<(String, String), Value>::new();
                while let Ok(message) = receiver.recv() {
                    let mut event = match message {
                        StoreMessage::Flush(done) => {
                            let _ = done.send(());
                            continue;
                        }
                        StoreMessage::PromptMetadata {
                            session,
                            turn,
                            data,
                        } => {
                            prompts.insert((session, turn), data);
                            continue;
                        }
                        StoreMessage::Event(event) => event,
                    };
                    if let Err(error) = persist_runtime_event(
                        &store,
                        &mut event,
                        &mut enricher,
                        &mut artifacts,
                        &mut prompts,
                    ) {
                        if let Some(id) = event.local_id() {
                            publish_event(
                                &listeners,
                                Event::Error {
                                    local_id: id.into(),
                                    turn_id: None,
                                    error: rpc_error(
                                        -32603,
                                        format!("Could not save conversation: {error:#}"),
                                    ),
                                },
                            );
                        }
                    }
                    publish_event(&listeners, event);
                }
            })?;
        result
            .recv()
            .context("Conversation persistence thread failed")??;
        *self.dispatcher.lock().unwrap() = Some(events);
        Ok(())
    }
}

fn publish_event(listeners: &Arc<Mutex<Vec<EventListener>>>, event: Event) {
    listeners.lock().unwrap().retain(|listener| match listener {
        EventListener::Window(tx) => tx.send(event.clone()).is_ok(),
        EventListener::Service(tx) => tx.send(event.clone()).is_ok(),
    });
}
fn persist_runtime_event(
    store: &crate::storage::SessionStore,
    event: &mut Event,
    enricher: &mut crate::product_events::enricher::EventEnricher,
    artifacts: &mut crate::session_artifacts::ArtifactIndex,
    prompts: &mut HashMap<(String, String), Value>,
) -> Result<()> {
    use crate::{
        product_events::{auth, enricher::should_persist},
        storage::SessionInput,
    };
    let Some(id) = event.local_id().map(str::to_owned) else {
        return Ok(());
    };
    // Permission memory belongs to the process session owner, before any
    // following completed tool update is canonicalized or broadcast.
    if let Event::PermissionDecision {
        tool_call_id,
        decision,
        ..
    } = event
    {
        enricher.remember_permission(&id, tool_call_id, decision.clone());
        return Ok(());
    }
    if matches!(event, Event::Exited { .. }) {
        prompts.retain(|(session, _), _| session != &id);
    }
    let Some(session) = store.get_session(&id)? else {
        return Ok(());
    };
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let mut message = match event {
        Event::SessionReady {
            session_id,
            response,
            ..
        } => {
            store.upsert_session(&SessionInput {
                id: session.id.clone(),
                agent_id: session.agent_id.clone(),
                cwd: session.cwd.clone(),
                acp_session_id: Some(session_id.clone()),
                title: Some(session.title.clone()),
                project_id: session.project_id.clone(),
                ..Default::default()
            })?;
            json!({"type":"session.ready","session_id":id,"acp_session_id":session_id,
                "agent_id":session.agent_id,"cwd":session.cwd,"config_options":response["configOptions"]})
        }
        Event::Update {
            turn_id, params, trusted_canonical, ..
        } => {
            let mut value = json!({"type":"session.event","session_id":id,"event":params.get("update").unwrap_or(params)});
            if let Some(turn) = turn_id {
                value["turn_id"] = json!(turn);
            }
            if let Some(canonical)=trusted_canonical { value["openma_event"]=canonical.clone(); }
            value
        }
        Event::BackgroundProcess {
            turn_id, message, ..
        } => {
            let mut value = message.clone();
            value["type"] = json!("session.background_process");
            value["session_id"] = json!(id);
            if let Some(turn) = turn_id {
                value["turn_id"] = json!(turn);
            }
            value
        }
        Event::TurnStarted {
            turn_id, prompt, ..
        } => {
            // The renderer persists display text/attachment metadata before
            // submitting. Headless callers need the same durable prompt fact.
            let old = store
                .load_history(&id)?
                .into_iter()
                .rev()
                .filter(|e| e.r#type == "user_prompt")
                .filter_map(|e| serde_json::from_str::<Value>(&e.data).ok())
                .find(|v| v["turn_id"] == *turn_id || v["client_id"] == *turn_id);
            let remembered = prompts.remove(&(id.clone(), turn_id.clone()));
            if remembered
                .as_ref()
                .is_some_and(|v| v["skip_user_prompt"] == true)
            {
                store.append_event(
                    &id,
                    "turn_started",
                    &json!({"turn_id":turn_id,"control":true}),
                )?;
                return Ok(());
            }
            let has_raw = old.is_some();
            let mut data=remembered.or(old).unwrap_or_else(||json!({"text":prompt.iter().filter_map(|p|p["text"].as_str()).collect::<Vec<_>>().join("\n"),"client_id":turn_id}));
            if data["client_id"].is_null() {
                data["client_id"] = json!(turn_id);
            }
            if !has_raw {
                store.append_event(&id, "user_prompt", &data)?;
            }
            data.as_object_mut().unwrap().remove("turn_id");
            let raw = data.clone();
            data["input_kind"] = json!("prompt");
            let canonical = crate::protocol::create_openma_event(&json!({
                "event_id":format!("user-message:{id}:{turn_id}"),"type":"user.message","session_id":id,
                "turn_id":turn_id,"source":{"kind":"user"},"occurred_at":now,"data":data,
                "raw":{"kind":"raw","source":"transport","event_type":"user_prompt","payload":raw,"received_at":now,"reason":"unknown"}
            }))?;
            store.append_event(&id, "openma_event", &canonical)?;
            store.append_event(&id, "turn_started", &json!({"turn_id":turn_id}))?;
            return Ok(());
        }
        Event::TurnComplete {
            turn_id, result, ..
        } => {
            let mut value = json!({"type":if result["stopReason"]=="cancelled"{"session.cancelled"}else{"session.complete"},"session_id":id,"turn_id":turn_id});
            for (from, to) in [
                ("stopReason", "stop_reason"),
                ("usage", "usage"),
                ("_meta", "meta"),
            ] {
                if let Some(v) = result.get(from) {
                    value[to] = v.clone();
                }
            }
            value
        }
        Event::CancelRequested { turn_id, .. } => {
            let mut value = json!({"type":"session.cancel_requested","session_id":id});
            if let Some(turn) = turn_id {
                value["turn_id"] = json!(turn);
            }
            value
        }
        Event::Error { turn_id, error, .. } => {
            // A queued operation has no durable turn until TurnStarted. Its
            // removal/failure is delivery feedback, not conversation history.
            // Use accepted-turn facts instead of matching an error's wording.
            if let Some(turn) = turn_id.as_ref() {
                let accepted = store.load_history(&id)?.into_iter().rev().any(|event| {
                    let Ok(value) = serde_json::from_str::<Value>(&event.data) else {
                        return false;
                    };
                    (event.r#type == "turn_started" && value["turn_id"] == *turn)
                        || (event.r#type == "openma_event"
                            && value["turn_id"] == *turn
                            && matches!(
                                value["type"].as_str(),
                                Some("user.message" | "turn.started")
                            ))
                });
                if !accepted {
                    prompts.remove(&(id.clone(), turn.clone()));
                    return Ok(());
                }
            }
            let required = auth::is_authentication_required(error, Some(&session.agent_id));
            let details = auth::session_error_details(error);
            let nested = details
                .as_ref()
                .and_then(|v| v["data"]["message"].as_str())
                .filter(|v| !v.trim().is_empty());
            let text = if required { nested } else { None }
                .or_else(|| details.as_ref().and_then(|v| v["message"].as_str()))
                .or(error.as_str())
                .unwrap_or("Session error");
            let mut value = json!({"type":"session.error","session_id":id,"message":auth::sanitize_message(text)});
            if let Some(turn) = turn_id {
                value["turn_id"] = json!(turn);
            }
            if required {
                value["code"] = json!("auth_required");
                value["agent_id"] = json!(session.agent_id);
            }
            if let Some(observation) = crate::session_auth::canonical_auth(&error["data"]["auth"]) {
                value["auth"] = observation;
            }
            if let Some(details) = details {
                value["error_details"] = details.clone();
                *error = details;
            }
            value
        }
        Event::Steering {
            turn_id,
            prompt,
            outcome,
            canonical,
            ..
        } => {
            if outcome == "injected" {
                let Some(canonical) = canonical else {
                    return Ok(());
                };
                if let Some(metadata) = prompts.remove(&(id.clone(), turn_id.clone())) {
                    for key in [
                        "text",
                        "attachments",
                        "annotations",
                        "session_references",
                        "client_id",
                    ] {
                        if let Some(value) = metadata.get(key) {
                            canonical["data"][key] = value.clone();
                        }
                    }
                    canonical["raw"] = json!({"kind":"raw","source":"transport","event_type":"user_prompt","payload":metadata,"received_at":now,"reason":"unknown"});
                }

                json!({"type":"session.steering","session_id":id,"turn_id":turn_id,"openma_event":canonical})
            } else {
                let text = prompt
                    .iter()
                    .filter_map(|p| p["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                store.append_event(
                    &id,
                    "user_prompt",
                    &json!({"text":text,"turn_id":turn_id,"client_id":turn_id}),
                )?;
                return Ok(());
            }
        }
        _ => return Ok(()),
    };
    let seed = if enricher.has_sequence(&id) {
        0
    } else {
        store.latest_openma_event_sequence(&id)?.max(0) as u64
    };
    message = enricher.enrich(&message, &now, seed)?;
    if let Some(canonical) = message.get("openma_event") {
        if should_persist(canonical) {
            if store.append_event(&id, "openma_event", canonical)? {
                artifacts.ingest(store, &id, canonical)?;
            }
        }
        match event {
            Event::Update { params, trusted_canonical, .. } => {
                params["openma_event"] = canonical.clone();
                *trusted_canonical = Some(canonical.clone());
            }
            Event::SessionReady { response, .. } => {
                response["openma_event"] = canonical.clone();
            }
            Event::TurnComplete { result, .. } => {
                result["openma_event"] = canonical.clone();
            }
            Event::BackgroundProcess {
                canonical: output, ..
            } => {
                *output = Some(canonical.clone());
            }
            Event::Steering {
                canonical: value, ..
            } => {
                *value = Some(canonical.clone());
            }
            _ => {}
        }
    }
    Ok(())
}

fn steering_fact(
    local: &str,
    turn: &str,
    active: Option<&str>,
    prompt: &[Value],
    outcome: &str,
) -> Option<Value> {
    if outcome != "injected" {
        return None;
    }
    let text = prompt
        .iter()
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    Some(
        json!({"schema":"oma.event.v1","schema_version":"oma.event.v1","event_id":format!("user-message:{local}:{turn}"),"type":"user.message","session_id":local,"turn_id":turn,"source":{"kind":"user"},"occurred_at":chrono::Utc::now().to_rfc3339(),"data":{"input_kind":"steering","outcome":"injected","text":text,"active_turn_id":active,"client_id":turn,"requested_delivery":"llm_boundary","effective_delivery":"llm_boundary","delivery_degraded":false}}),
    )
}

// A closed actor can finish dropping while a replacement with the same local
// identity is already starting. Count leases instead of deleting the shared key;
// RAII also releases the count if shutdown aborts a still-running task.
struct ActiveSessionLease {
    registry: Arc<Mutex<HashMap<String, usize>>>,
    id: String,
}
impl ActiveSessionLease {
    fn new(registry: Arc<Mutex<HashMap<String, usize>>>, id: String) -> Self {
        *registry.lock().unwrap().entry(id.clone()).or_default() += 1;
        Self { registry, id }
    }
}
impl Drop for ActiveSessionLease {
    fn drop(&mut self) {
        let mut registry = self.registry.lock().unwrap();
        if let Some(count) = registry.get_mut(&self.id) {
            *count -= 1;
            if *count == 0 { registry.remove(&self.id); }
        }
    }
}

/// Cloneable command-only handle lets the runner share the existing session host.
#[derive(Clone)]
pub struct RuntimeSender {
    commands: async_mpsc::UnboundedSender<Command>,
    event_sink: EventSink,
}
impl RuntimeSender {
    /// Removal owns the stop barrier: cancel the current prompt, allow its
    /// authoritative response up to three seconds, then dispose the process.
    pub fn stop_for_removal(&self, local_id: &str) -> Result<mpsc::Receiver<()>> {
        let (reply, receiver) = mpsc::channel();
        self.send(Command::StopForRemoval { local_id: local_id.into(), reply })?;
        Ok(receiver)
    }
    pub fn flush_persistence(&self, timeout: Duration) -> Result<()> {
        if let Some(dispatcher) = self.event_sink.dispatcher.lock().unwrap().as_ref() {
            let (tx, rx) = mpsc::channel();
            dispatcher.send(StoreMessage::Flush(tx)).context("Conversation persistence stopped")?;
            rx.recv_timeout(timeout).context("Conversation persistence flush timed out")?;
        }
        Ok(())
    }
    /// Use the authenticated live ACP connection. False means there is no actor
    /// and the caller may use the original agent-setup fallback.
    pub fn logout_session(&self, local_id: impl Into<String>) -> Result<mpsc::Receiver<std::result::Result<bool, Value>>> {
        let (reply, receiver) = mpsc::channel();
        self.send(Command::Logout { local_id: local_id.into(), reply })?;
        Ok(receiver)
    }
    /// Restart the same conversation. The correlated response resolves only
    /// after setup succeeds, or immediately as `pending` for after-turn mode.
    pub fn restart_session(&self, start: StartSession, options: SessionOptions, mode: RestartMode) -> Result<mpsc::Receiver<std::result::Result<Value, Value>>> {
        let (reply, receiver) = mpsc::channel();
        self.send(Command::Restart { start, options, mode, reply })?;
        Ok(receiver)
    }
    /// Unlike a broadcast SnapshotState, this response cannot be confused with
    /// a status request made before the caller captured its history turn IDs.
    pub fn inspect_status(&self, local_id: &str) -> Result<mpsc::Receiver<RuntimeStatus>> {
        let (reply, receiver) = mpsc::channel();
        self.send(Command::InspectStatus { local_id: local_id.into(), reply })?;
        Ok(receiver)
    }
    /// Original sessionRuntimeStatus: capture the live process, then resolve the
    /// currently managed installation without blocking the session actor.
    pub fn runtime_version_status(&self, local_id: &str, root: PathBuf) -> Result<mpsc::Receiver<std::result::Result<Option<Value>, String>>> {
        let (reply, process) = mpsc::channel();
        self.send(Command::InspectRuntimeVersion { local_id: local_id.into(), reply })?;
        let (reply, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let result = (|| -> std::result::Result<Option<Value>, String> {
                let Some(mut state) = process.recv_timeout(Duration::from_secs(10)).map_err(|e|e.to_string())? else {return Ok(None)};
                if let Some(entry)=crate::agents::registry_entries(&root).into_iter().find(|e|e["id"]==state["agent_id"]) {
                    if let Some(version)=crate::agent_updates::read(&root,&entry).installed_version {state["installed_version"]=json!(version);}
                }
                state["restart_required"]=json!(state["running_version"].as_str().filter(|v|!v.is_empty()).zip(state["installed_version"].as_str().filter(|v|!v.is_empty())).is_some_and(|(a,b)|a!=b));
                Ok(Some(state))
            })();
            let _=reply.send(result);
        });
        Ok(receiver)
    }
    pub fn has_local_processes(&self) -> bool {
        !self.event_sink.active_processes.lock().unwrap().is_empty()
    }
    /// Close every process-owned session, then wait for canonical persistence.
    pub fn shutdown(&self, timeout: Duration) -> Result<()> {
        let started = Instant::now();
        let _ = self.commands.send(Command::Shutdown);
        let (lock, signal) = &*self.event_sink.finished;
        let done = lock.lock().unwrap();
        let (done, _) = signal
            .wait_timeout_while(done, timeout, |done| !*done)
            .unwrap();
        anyhow::ensure!(*done, "Agent shutdown timed out");
        drop(done);
        if let Some(dispatcher) = self.event_sink.dispatcher.lock().unwrap().as_ref() {
            let (tx, rx) = mpsc::channel();
            dispatcher
                .send(StoreMessage::Flush(tx))
                .context("Conversation persistence stopped")?;
            rx.recv_timeout(timeout.saturating_sub(started.elapsed()))
                .context("Conversation persistence flush timed out")?;
        }
        Ok(())
    }

    pub fn subscribe(&self) -> async_mpsc::UnboundedReceiver<Event> {
        self.event_sink.service()
    }
    pub fn remember_prompt(&self, local: &str, turn: &str, metadata: Value) -> Result<()> {
        if let Some(dispatcher) = self.event_sink.dispatcher.lock().unwrap().as_ref() {
            dispatcher
                .send(StoreMessage::PromptMetadata {
                    session: local.into(),
                    turn: turn.into(),
                    data: metadata,
                })
                .context("Conversation persistence stopped")?;
        }
        Ok(())
    }
    pub fn send(&self, command: Command) -> Result<()> {
        if let Some(t) = self.event_sink.telemetry.lock().unwrap().as_ref() {
            t.runtime_command(&command);
        }
        self.commands
            .send(command)
            .context("Backchat runtime stopped")
    }
}

/// This handle never blocks the GPUI main thread on network, process or filesystem IO.
pub struct Runtime {
    commands: async_mpsc::UnboundedSender<Command>,
    events: mpsc::Receiver<Event>,
    event_sink: EventSink,
    shutdown_on_drop: bool,
}
impl Runtime {
    pub fn sender(&self) -> RuntimeSender {
        RuntimeSender {
            commands: self.commands.clone(),
            event_sink: self.event_sink.clone(),
        }
    }
    /// Windows attached to the same storage root observe the same process-owned sessions.
    pub fn shared(root: &std::path::Path) -> Result<Self> {
        static RUNTIMES: std::sync::OnceLock<Mutex<HashMap<PathBuf, RuntimeSender>>> =
            std::sync::OnceLock::new();
        let key = root.canonicalize().unwrap_or_else(|_| {
            if root.is_absolute() {
                root.to_path_buf()
            } else {
                std::env::current_dir().unwrap_or_default().join(root)
            }
        });
        let mut runtimes = RUNTIMES
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap();
        if let Some(shared) = runtimes
            .get(&key)
            .filter(|shared| !shared.commands.is_closed())
        {
            return Ok(Self {
                commands: shared.commands.clone(),
                events: shared.event_sink.window(),
                event_sink: shared.event_sink.clone(),
                shutdown_on_drop: false,
            });
        }
        let mut runtime = Self::new()?;
        runtime.event_sink.persist(&key)?;
        *runtime.event_sink.browser.lock().unwrap() = Some((
            key.clone(),
            crate::browser_harness::BrowserHarness::shared(&key)?,
            crate::browser_plugin::BrowserPlugin::shared(&key)?,
        ));
        runtime.shutdown_on_drop = false;
        runtimes.insert(key, runtime.sender());
        Ok(runtime)
    }
    pub fn new() -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let (commands, mut incoming) = async_mpsc::unbounded_channel();
        let event_sink = EventSink::default();
        let receiver = event_sink.window();
        let events = event_sink.clone();
        let finished = event_sink.finished.clone();
        std::thread::Builder::new()
            .name("backchat-agents".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let mut sessions: HashMap<String, async_mpsc::UnboundedSender<Command>> =
                        HashMap::new();
                    let mut tasks = tokio::task::JoinSet::new();
                    while let Some(command) = incoming.recv().await {
                        let command = match command {
                            Command::Start(start) => Command::StartConfigured {
                                start,
                                options: SessionOptions::default(),
                            },
                            other => other,
                        };
                        match command {
                            Command::StartConfigured {
                                mut start,
                                mut options,
                            } => {
                                events.attach_browser(&mut start, &mut options);
                                if let Some(existing) = sessions
                                    .get(&start.local_id)
                                    .filter(|sender| !sender.is_closed())
                                {
                                    let _ = existing.send(Command::Snapshot {
                                        local_id: start.local_id.clone(),
                                    });
                                    continue;
                                }
                                let (sender, receiver) = async_mpsc::unbounded_channel();
                                sessions.insert(start.local_id.clone(), sender);
                                let active = events.active_processes.clone();
                                let id = start.local_id.clone();
                                let process = ActiveSessionLease::new(active, id);
                                let events = events.clone();
                                tasks.spawn(async move {
                                    let _process = process;
                                    session_loop(start, options, receiver, events, None).await;
                                });
                            }
                            Command::Restart { mut start, mut options, mode, reply } => {
                                events.attach_browser(&mut start, &mut options);
                                let request = Command::Restart { start: start.clone(), options: options.clone(), mode, reply: reply.clone() };
                                if sessions.get(&start.local_id).is_some_and(|sender| sender.send(request).is_ok()) { continue; }
                                let (sender, receiver) = async_mpsc::unbounded_channel();
                                sessions.insert(start.local_id.clone(), sender);
                                let active = events.active_processes.clone();
                                let id = start.local_id.clone();
                                let process = ActiveSessionLease::new(active, id);
                                let events = events.clone();
                                tasks.spawn(async move {
                                    let _process = process;
                                    session_loop(start, options, receiver, events, Some(reply)).await;
                                });
                            }
                            Command::StopForRemoval { local_id, reply } => {
                                let sent = sessions.get(&local_id).is_some_and(|sender| sender.send(Command::StopForRemoval { local_id: local_id.clone(), reply: reply.clone() }).is_ok());
                                if !sent { let _ = reply.send(()); }
                            }
                            Command::EndSession { local_id } => {
                                let sent=sessions.get(&local_id).is_some_and(|sender|sender.send(Command::EndSession { local_id:local_id.clone() }).is_ok());
                                if !sent { let _=events.send(Event::Error { local_id,turn_id:None,error:rpc_error(-32001,"no such active session") }); }
                            }
                            Command::Logout { local_id, reply } => {
                                let sent = sessions.get(&local_id).is_some_and(|sender| sender.send(Command::Logout { local_id: local_id.clone(), reply: reply.clone() }).is_ok());
                                if !sent { let _ = reply.send(Ok(false)); }
                            }
                            Command::Shutdown => break,
                            Command::InspectRuntimeVersion { local_id, reply } => {
                                let sent=sessions.get(&local_id).is_some_and(|sender|sender.send(Command::InspectRuntimeVersion {local_id:local_id.clone(),reply:reply.clone()}).is_ok());
                                if !sent { let _=reply.send(None); }
                            }
                            Command::InspectStatus { local_id, reply } => {
                                let sent = sessions.get(&local_id).is_some_and(|sender| {
                                    sender.send(Command::InspectStatus {
                                        local_id: local_id.clone(), reply: reply.clone(),
                                    }).is_ok()
                                });
                                if !sent { let _ = reply.send(RuntimeStatus::default()); }
                            }
                            Command::Snapshot { local_id } => {
                                let sent = sessions.get(&local_id).is_some_and(|sender| {
                                    sender
                                        .send(Command::Snapshot {
                                            local_id: local_id.clone(),
                                        })
                                        .is_ok()
                                });
                                if !sent {
                                    let _ = events.send(Event::SnapshotState {
                                        local_id,
                                        active_turn_id: None,
                                        active_prompt: None,
                                        queued: vec![],
                                        ready: false,
                                    });
                                }
                            }
                            command => {
                                let local_id = command.local_id().unwrap_or_default().to_string();
                                if let Some(sender) = sessions.get(&local_id) {
                                    if sender.send(command).is_err() {
                                        let _ = events.send(Event::Error {
                                            local_id,
                                            turn_id: None,
                                            error: rpc_error(
                                                -32001,
                                                "Agent session is no longer running",
                                            ),
                                        });
                                    }
                                } else {
                                    let _ = events.send(Event::Error {
                                        local_id,
                                        turn_id: None,
                                        error: rpc_error(-32001, "Agent session is not connected"),
                                    });
                                }
                            }
                        }
                    }
                    for (local_id, sender) in sessions {
                        let _ = sender.send(Command::Close { local_id });
                    }
                    let _ = tokio::time::timeout(Duration::from_secs(3), async {
                        while tasks.join_next().await.is_some() {}
                    })
                    .await;
                });
                runtime.shutdown_timeout(Duration::from_secs(2));
                let (lock, signal) = &*finished;
                *lock.lock().unwrap() = true;
                signal.notify_all();
            })?;
        Ok(Self {
            commands,
            events: receiver,
            event_sink,
            shutdown_on_drop: true,
        })
    }
    pub fn remember_prompt(&self, local: &str, turn: &str, metadata: Value) -> Result<()> {
        if let Some(dispatcher) = self.event_sink.dispatcher.lock().unwrap().as_ref() {
            dispatcher
                .send(StoreMessage::PromptMetadata {
                    session: local.into(),
                    turn: turn.into(),
                    data: metadata,
                })
                .context("Conversation persistence stopped")?;
        }
        Ok(())
    }
    pub fn send(&self, command: Command) -> Result<()> {
        if let Some(t) = self.event_sink.telemetry.lock().unwrap().as_ref() {
            t.runtime_command(&command);
        }
        self.commands
            .send(command)
            .context("Backchat runtime stopped")
    }
    pub fn try_recv(&self) -> std::result::Result<Event, mpsc::TryRecvError> {
        self.events.try_recv()
    }
    pub fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> std::result::Result<Event, mpsc::RecvTimeoutError> {
        self.events.recv_timeout(timeout)
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        if self.shutdown_on_drop {
            let _ = self.commands.send(Command::Shutdown);
        }
    }
}

#[derive(Clone)]
struct Prompt {
    turn_id: String,
    content: Vec<Value>,
}
enum Operation {
    Initialize,
    Setup(String),
    Prompt(String),
    Steer(Prompt, String),
    Authenticate,
    Logout(PendingLogout),
    SetMode(String),
    CursorMode(String, bool),
    CursorConfig(String, bool),
    Other(String),
}
// Correlated calls must settle even if the connection is closed or restarted.
struct PendingLogout(Option<LogoutReply>);
impl PendingLogout {
    fn finish(&mut self, result: std::result::Result<bool, Value>) {
        if let Some(reply) = self.0.take() { let _ = reply.send(result); }
    }
}
impl Drop for PendingLogout {
    fn drop(&mut self) { self.finish(Err(rpc_error(-32001, "Agent connection closed before logout completed"))); }
}
struct Pending {
    operation: Operation,
    sent: Instant,
}
struct Ask {
    id: Value,
    method: String,
    params: Value,
}
struct RestartRequest {
    start: StartSession,
    mode: RestartMode,
    reply: Option<RestartReply>,
}
struct RestartPlan {
    start: StartSession,
    options: SessionOptions,
    queue: VecDeque<Prompt>,
    reply: Option<RestartReply>,
}
struct Session {
    reconnect_reply: Mutex<Option<RestartReply>>,
    reconnect_failed: std::sync::atomic::AtomicBool,
    restarting: bool,
    restart_pending: Option<RestartRequest>,
    established: bool,
    auth_error: Option<Value>,
    auth_model: Option<Value>,
    options: SessionOptions,
    setup_response: Value,
    start: StartSession,
    connection: Connection,
    events: EventSink,
    capabilities: Value,
    initialization: Value,
    session_id: Option<String>,
    ready: bool,
    cursor_restricted: bool,
    callback_sequence: u64,
    callback_traces: HashMap<String, (String, String, Option<String>, Option<String>)>,
    child_sessions: std::collections::HashSet<String>,
    permission_decisions: std::collections::HashSet<String>,
    pending: HashMap<u64, Pending>,
    asks: HashMap<String, Ask>,
    queue: VecDeque<Prompt>,
    active: Option<String>,
    active_content: HashMap<String, Vec<Value>>,
    terminals: HashMap<String, Terminal>,
    steering: Option<String>,
    external_turn: Option<(String, bool, bool)>,
    tool_turn_owners: HashMap<String, String>,
    unclaimed_updates: Vec<Value>,
    callbacks: async_mpsc::UnboundedSender<(Value, std::result::Result<Value, Value>)>,
}

async fn session_loop(
    mut start: StartSession,
    mut options: SessionOptions,
    mut commands: async_mpsc::UnboundedReceiver<Command>,
    events: EventSink,
    mut reconnect_reply: Option<RestartReply>,
) {
    let mut queue = VecDeque::new();
    let mut restarting = reconnect_reply.is_some();
    while let Some(plan) = session_generation(start, options, &mut commands, events.clone(), queue, reconnect_reply, restarting).await {
        start = plan.start;
        options = plan.options;
        queue = plan.queue;
        reconnect_reply = plan.reply;
        restarting = true;
    }
}
async fn session_generation(
    start: StartSession,
    options: SessionOptions,
    commands: &mut async_mpsc::UnboundedReceiver<Command>,
    events: EventSink,
    queue: VecDeque<Prompt>,
    reconnect_reply: Option<RestartReply>,
    restarting: bool,
) -> Option<RestartPlan> {
    let (connection, mut wire) = match Connection::spawn(&start.agent, &start.cwd) {
        Ok(value) => value,
        Err(error) => {
            let error = rpc_error(-32001, format!("{error:#}"));
            if let Some(reply) = reconnect_reply { let _ = reply.send(Err(error.clone())); }
            for prompt in queue { let _ = events.send(Event::Error { local_id: start.local_id.clone(), turn_id: Some(prompt.turn_id), error: error.clone() }); }
            let _ = events.send(Event::Error { local_id: start.local_id, turn_id: None, error });
            return None;
        }
    };
    let (callbacks, mut results) = async_mpsc::unbounded_channel();
    let mut session = Session {
        reconnect_reply: Mutex::new(reconnect_reply),
        reconnect_failed: std::sync::atomic::AtomicBool::new(false),
        restarting,
        restart_pending: None,
        established: false,
        auth_error: None,
        auth_model: None,
        options,
        setup_response: Value::Null,
        session_id: start.acp_session_id.clone(),
        start,
        connection,
        events,
        capabilities: Value::Null,
        initialization: Value::Null,
        ready: false,
        cursor_restricted: false,
        callback_sequence: 1,
        callback_traces: HashMap::new(),
        child_sessions: std::collections::HashSet::new(),
        permission_decisions: std::collections::HashSet::new(),
        pending: HashMap::new(),
        asks: HashMap::new(),
        queue,
        active: None,
        active_content: HashMap::new(),
        terminals: HashMap::new(),
        steering: None,
        external_turn: None,
        tool_turn_owners: HashMap::new(),
        unclaimed_updates: vec![],
        callbacks,
    };
    let mut initialize = json!({"protocolVersion":1,"clientInfo":{"name":"backchat","title":"Backchat","version":env!("CARGO_PKG_VERSION")},"clientCapabilities":{"plan":{},"_meta":{"subagent-transcript":true,"terminal_output":true},"fs":{"readTextFile":true,"writeTextFile":true},"terminal":true,"elicitation":{"form":{},"url":{}},"session":{"configOptions":{"boolean":{}},"compaction":{}}}});
    if matches!(
        session.options.agent_id.as_deref(),
        Some("claude-acp" | "dsh-acp")
    ) {
        initialize["clientCapabilities"]["subagents"] = json!({});
    }
    if let Err(error) = session.request("initialize", initialize, Operation::Initialize) {
        session.fail(None, rpc_error(-32001, error.to_string()));
        session.cancel_queue("Session initialization failed");
        return None;
    }
    let mut timer = tokio::time::interval(Duration::from_secs(1));
    let mut end_request:Option<u64>=None;
    let mut end_finished=false;
    let mut removal_replies: Vec<mpsc::Sender<()>> = Vec::new();
    let mut removal_deadline = None;
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(Command::StopForRemoval { reply, .. }) => {
                    removal_replies.push(reply);
                    if removal_deadline.is_none() {
                        // I1/I5: cancellation still waits for the prompt response.
                        // No pending prompt may start while its owner is removed.
                        session.ready=false; session.queue.clear(); session.queue_changed();
                        if let Some(mut restart)=session.restart_pending.take() { if let Some(reply)=restart.reply.take() { let _=reply.send(Err(rpc_error(-32800,"Session disposed"))); } }
                        if session.is_busy() { let _=session.command(Command::Cancel { local_id:session.id() }).await; }
                        session.cancel_asks();
                        removal_deadline=Some(tokio::time::Instant::now()+Duration::from_secs(3));
                    }
                }
                Some(Command::EndSession {..}) => {
                    if session.capabilities.pointer("/sessionCapabilities/close").is_none_or(Value::is_null) {
                        let agent=session.options.agent_id.as_deref().unwrap_or("Agent");
                        session.fail(None,rpc_error(-32601,format!("{agent} does not support session/close")));
                        continue;
                    }
                    if end_request.is_none() && !end_finished {
                        session.ready=false;session.cancel_asks();session.queue.clear();session.queue_changed();
                        if let Some(mut restart)=session.restart_pending.take(){if let Some(reply)=restart.reply.take(){let _=reply.send(Err(rpc_error(-32800,"Session closed")));}}
                        // Pinned common AcpSession.disposeOnce awaits closeSession before
                        // killing the child. Keep the actor responsive to shutdown/callbacks.
                        match session.connection.request("session/close",json!({"sessionId":session.session_id})) {
                            Ok(id)=>end_request=Some(id),Err(_)=>end_finished=true,
                        }
                    }
                }
                None | Some(Command::Close {..}) | Some(Command::Shutdown) => {session.cancel_asks();session.cancel_queue("Session closed");session.connection.close();let code=tokio::time::timeout(Duration::from_secs(3),async{while let Some(event)=wire.recv().await{if let WireEvent::Exited(code)=event{return code}}None}).await.ok().flatten();session.emit(Event::Exited{local_id:session.id(),code});break;}
                Some(command) => if let Err(error) = session.command(command).await { session.fail(None, rpc_error(-32602, format!("{error:#}"))); },
            },
            message = wire.recv() => match message {
                Some(WireEvent::Message(value)) if end_request.is_some() && value["id"].as_u64()==end_request && value.get("method").is_none() => {end_finished=true;}
                Some(WireEvent::Message(value)) => if let Err(error) = session.message(value).await { let active=session.active.take();session.fail(active, rpc_error(-32603, format!("{error:#}")));session.cancel_asks();session.cancel_queue("Agent protocol error");session.connection.close();break; },
                Some(WireEvent::Stderr(text)) => session.emit(Event::Stderr { local_id: session.id(), text }),
                Some(WireEvent::Error(_)) if end_request.is_some()=>{end_finished=true;}
                Some(WireEvent::Error(error)) => { let turn = session.active.take(); session.fail(turn, rpc_error(-32001, error)); session.cancel_asks(); session.cancel_queue("Agent connection failed"); session.connection.close(); break; }
                Some(WireEvent::Exited(_)) if end_request.is_some() => {end_finished=true;}
                Some(WireEvent::Exited(code)) => { if let Some(turn) = session.active.take() { session.fail(Some(turn), rpc_error(-32001, "Agent exited before answering the prompt")); } session.cancel_asks(); session.cancel_queue("Agent exited"); session.emit(Event::Exited { local_id: session.id(), code }); break; }
                None if end_request.is_some()=>{end_finished=true;}
                None => break,
            },
            result = results.recv() => if let Some((id,result)) = result { let _ = session.respond_callback(id,result); },
            _ = async { if let Some(deadline) = removal_deadline { tokio::time::sleep_until(deadline).await; } else { std::future::pending::<()>().await; } }, if end_request.is_none() => {},
            _ = timer.tick() => {
                let expired: Vec<_> = session.pending.iter().filter(|(_,p)| matches!(p.operation,Operation::Initialize|Operation::Setup(_)|Operation::CursorMode(..)|Operation::CursorConfig(..)) && p.sent.elapsed()>Duration::from_secs(60)).map(|(id,_)| *id).collect();
                if !expired.is_empty() { session.fail(None,rpc_error(-32001,"Agent initialization/session setup timed out")); session.cancel_asks(); session.cancel_queue("Session setup timed out"); session.connection.close(); break; }
            }
        }
        if !removal_replies.is_empty() && end_request.is_none() && !end_finished
            && (!session.is_busy() || removal_deadline.is_some_and(|at|tokio::time::Instant::now()>=at)) {
            session.ready=false; session.cancel_asks();
            if session.session_id.is_some() && session.capabilities.pointer("/sessionCapabilities/close").is_some_and(|v| !v.is_null()) {
                match session.connection.request("session/close", json!({"sessionId":session.session_id})) {
                    Ok(id)=>end_request=Some(id), Err(_)=>end_finished=true,
                }
            } else { end_finished=true; }
        }
        if end_finished {
                    session.connection.close();
                    for (_,terminal) in session.terminals.drain() { terminal.lease.stop("session_disposed"); }
                    let code=tokio::time::timeout(Duration::from_secs(3),async{while let Some(event)=wire.recv().await{if let WireEvent::Exited(code)=event{return code}}None}).await.ok().flatten();
                    if removal_replies.is_empty() {
                    let now=chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis,true);
                    let canonical=crate::protocol::create_openma_event(&json!({"event_id":format!("session-terminated:{}",session.id()),"type":"session.terminated","session_id":session.id(),"source":{"kind":"harness","harness":session.options.agent_id.as_deref().unwrap_or("unknown"),"adapter":"acp"},"occurred_at":now,"data":{"reason":"closed"}})).expect("valid session termination");
                    session.emit(Event::Update{local_id:session.id(),turn_id:Some(String::new()),params:json!({"sessionId":session.session_id,"update":{"sessionUpdate":"session_info_update"},"openma_event":canonical}),trusted_canonical:Some(canonical)});
                    }
                    session.emit(Event::Exited{local_id:session.id(),code});
            break;
        }
        if session.reconnect_failed.load(std::sync::atomic::Ordering::Acquire) {
            session.cancel_asks();
            session.cancel_queue("Session restart failed");
            session.connection.close();
            break;
        }
        if session.restart_pending.as_ref().is_some_and(|request| request.mode == RestartMode::Now || !session.is_busy()) {
            let request = session.restart_pending.take().unwrap();
            session.ready = false;
            session.cancel_asks();
            if let Some(turn) = session.active.take() {
                session.emit(Event::CancelRequested { local_id: session.id(), turn_id: Some(turn.clone()) });
                session.fail(Some(turn), rpc_error(-32800,"Session restarted"));
            }
            if let Some((turn,_,_)) = session.external_turn.take() {
                session.fail(Some(turn), rpc_error(-32800,"Session restarted"));
            }
            for pending in std::mem::take(&mut session.pending).into_values() {
                if let Operation::Steer(prompt, _) = pending.operation {
                    session.fail(Some(prompt.turn_id), rpc_error(-32800,"Session restarted"));
                }
            }
            session.connection.close();
            for (_, terminal) in session.terminals.drain() { terminal.lease.stop("session_disposed"); }
            let _ = tokio::time::timeout(Duration::from_secs(3), async { while let Some(event)=wire.recv().await { if matches!(event,WireEvent::Exited(_)) {break;} } }).await;
            let mut start = session.start.clone();
            start.agent = request.start.agent;
            start.mcp_servers = request.start.mcp_servers;
            start.acp_session_id = session.session_id.clone();
            let mut options = session.options.clone();
            options.fork_from_session_id = None;
            options.fork_point = None;
            return Some(RestartPlan { start, options, queue: std::mem::take(&mut session.queue), reply: request.reply });
        }
    }
    if !removal_replies.is_empty() {
        session.connection.close();
        let _=tokio::time::timeout(Duration::from_secs(3),async{while let Some(event)=wire.recv().await { if matches!(event,WireEvent::Exited(_)) { break; } }}).await;
    }
    if let Some(reply) = session.reconnect_reply.lock().unwrap().take() {
        let _ = reply.send(Err(rpc_error(-32001,"Agent exited before session restart completed")));
    }
    for (_, terminal) in session.terminals.drain() {
        terminal.lease.stop("session_disposed");
    }
    for reply in removal_replies { let _=reply.send(()); }
    None
}

impl Session {
    fn id(&self) -> String {
        self.start.local_id.clone()
    }
    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }
    fn fail(&self, turn_id: Option<String>, error: Value) {
        if turn_id.is_none() {
            if self.restarting && !self.established { self.reconnect_failed.store(true, std::sync::atomic::Ordering::Release); }
            if let Some(reply) = self.reconnect_reply.lock().unwrap().take() {
                let _ = reply.send(Err(error.clone()));
            }
        }
        self.emit(Event::Error {
            local_id: self.id(),
            turn_id,
            error,
        });
    }
    fn request(&mut self, method: &str, params: Value, operation: Operation) -> Result<()> {
        let id = self.connection.request(method, params)?;
        self.pending.insert(
            id,
            Pending {
                operation,
                sent: Instant::now(),
            },
        );
        Ok(())
    }
    fn sid(&self) -> Result<&str> {
        self.session_id
            .as_deref()
            .context("Session has not been created")
    }
    fn queue_changed(&self) {
        self.emit(Event::QueueChanged {
            local_id: self.id(),
            turn_ids: self.queue.iter().map(|p| p.turn_id.clone()).collect(),
        });
    }
    fn cancel_queue(&mut self, message: &str) {
        for prompt in self.queue.drain(..).collect::<Vec<_>>() {
            self.fail(Some(prompt.turn_id), rpc_error(-32800, message));
        }
        self.queue_changed();
    }
    fn is_busy(&self) -> bool { self.active.is_some() || self.steering.is_some() || self.external_turn.is_some() }
    fn drain(&mut self) -> Result<()> {
        if self.ready && self.restart_pending.is_none()
            && self.active.is_none()
            && self.steering.is_none()
            && self.external_turn.is_none()
        {
            if let Some(prompt) = self.queue.pop_front() {
                self.request(
                    "session/prompt",
                    json!({"sessionId":self.sid()?,"prompt":prompt.content}),
                    Operation::Prompt(prompt.turn_id.clone()),
                )?;
                self.active = Some(prompt.turn_id.clone());
                self.active_content
                    .insert(prompt.turn_id.clone(), prompt.content.clone());
                self.emit(Event::TurnStarted {
                    local_id: self.id(),
                    turn_id: prompt.turn_id,
                    prompt: prompt.content,
                });
                self.queue_changed();
            }
        }
        Ok(())
    }
    fn setup_params(&self) -> Result<Value> {
        let servers = self
            .start
            .mcp_servers
            .iter()
            .filter(|server| match server["type"].as_str() {
                Some("http") => self.capabilities["mcpCapabilities"]["http"] == true,
                Some("sse") => self.capabilities["mcpCapabilities"]["sse"] == true,
                _ => true,
            })
            .cloned()
            .collect::<Vec<_>>();
        let mut params = json!({"cwd":self.start.cwd,"mcpServers":servers});
        if !self.options.additional_directories.is_empty() {
            if self
                .capabilities
                .pointer("/sessionCapabilities/additionalDirectories")
                .is_none_or(Value::is_null)
            {
                bail!("Agent does not support additional workspace directories");
            }
            params["additionalDirectories"] = json!(self.options.additional_directories);
        }
        if self.options.request_meta.is_object() {
            params["_meta"] = self.options.request_meta.clone();
        }
        Ok(params)
    }
    fn setup_with(&mut self, method: &str) -> Result<()> {
        let mut params = self.setup_params()?;
        if method == "session/new" {
            self.session_id = None;
        } else if let Some(id) = &self.session_id {
            params["sessionId"] = json!(id);
        }
        self.request(method, params, Operation::Setup(method.into()))
    }
    fn setup(&mut self) -> Result<()> {
        if let Some(parent) = self.options.fork_from_session_id.take() {
            let level = initialized_fork_support(&self.initialization);
            if level == ForkSupport::None {
                bail!("Agent does not support session forks");
            }
            let mut params = self.setup_params()?;
            params["sessionId"] = json!(parent);
            if let Some(point) = &self.options.fork_point {
                if level != ForkSupport::Message {
                    bail!("Agent does not support forks at a message");
                }
                let mut meta = params.get("_meta").cloned().unwrap_or_else(|| json!({}));
                merge_json(&mut meta, fork_request_meta(point));
                params["_meta"] = meta;
            }
            return self.request(
                "session/fork",
                params,
                Operation::Setup("session/fork".into()),
            );
        }
        let method = if self.session_id.is_some() {
            if self
                .capabilities
                .pointer("/sessionCapabilities/resume")
                .is_some_and(|v| !v.is_null())
            {
                "session/resume"
            } else if self.capabilities["loadSession"] == true {
                "session/load"
            } else {
                "session/new"
            }
        } else {
            "session/new"
        };
        self.setup_with(method)
    }
    async fn command(&mut self, command: Command) -> Result<()> {
        if let Command::CancelTurn { turn_id, .. } = &command {
            if self.active.as_deref() != Some(turn_id.as_str())
                && self
                    .external_turn
                    .as_ref()
                    .is_none_or(|(id, _, _)| id != turn_id)
            {
                return Ok(());
            }
        }
        match command {
            Command::Restart { start, mode, reply, .. } => {
                if self.reconnect_reply.lock().unwrap().is_some() {
                    let _ = reply.send(Err(rpc_error(-32001,"Session restart is already in progress")));
                    return Ok(());
                }
                let pending = mode == RestartMode::AfterTurn && self.is_busy();
                let reply = if pending {
                    let result = json!({"session_id":self.id(),"status":"pending"});
                    let _ = reply.send(Ok(result.clone()));
                    self.emit(Event::Response { local_id:self.id(),method:"session/restart_pending".into(),result });
                    None
                } else { Some(reply) };
                self.restart_pending = Some(RestartRequest { start, mode, reply });
            }
            Command::InspectRuntimeVersion { reply, .. } => {
                if !self.established {let _=reply.send(None);} else {
                    let ids=self.active.iter().chain(self.external_turn.iter().map(|(id,_,_)|id)).cloned().collect::<Vec<_>>();
                    let mut state=json!({"session_id":self.id(),"agent_id":self.options.agent_id.as_deref().unwrap_or_default(),"busy":self.is_busy(),"active_turn_ids":ids,"restart_pending":self.restart_pending.is_some()});
                    if let Some(version)=self.initialization["agentInfo"]["version"].as_str().filter(|v|!v.is_empty()){state["running_version"]=json!(version);}
                    let _=reply.send(Some(state));
                }
            }
            Command::InspectStatus { reply, .. } => {
                let active_turn_ids = self.active.iter()
                    .chain(self.external_turn.iter().map(|(id, _, _)| id))
                    .cloned().collect();
                let _ = reply.send(RuntimeStatus { ready: self.ready, active_turn_ids });
            }
            Command::Snapshot { .. } => {
                if !self.initialization.is_null() {
                    self.emit(Event::Initialized {
                        local_id: self.id(),
                        response: self.initialization.clone(),
                    });
                }
                if self.ready {
                    self.emit(Event::SessionReady {
                        local_id: self.id(),
                        session_id: self.sid()?.into(),
                        response: self.setup_response.clone(),
                    });
                }
                let active_turn_id = self
                    .active
                    .clone()
                    .or_else(|| self.external_turn.as_ref().map(|(id, _, _)| id.clone()));
                self.emit(Event::SnapshotState {
                    local_id: self.id(),
                    active_prompt: active_turn_id
                        .as_ref()
                        .and_then(|id| self.active_content.get(id).cloned()),
                    active_turn_id,
                    queued: self
                        .queue
                        .iter()
                        .map(|p| (p.turn_id.clone(), p.content.clone()))
                        .collect(),
                    ready: self.ready,
                });
                self.queue_changed();
                for ask in self.asks.values() {
                    self.emit(Event::Request {
                        local_id: self.id(),
                        request_id: ask.id.clone(),
                        method: ask.method.clone(),
                        params: ask.params.clone(),
                    });
                }
            }
            Command::SetPermissionPolicy { policy, .. } => {
                self.options.permission_policy = Some(policy)
            }
            Command::Prompt {
                turn_id, prompt, ..
            } => {
                if prompt.is_empty() {
                    bail!("Prompt cannot be empty");
                }
                if let Some(error) = &self.auth_error {
                    self.fail(Some(turn_id), error.clone());
                    return Ok(());
                }
                if self.active.as_deref() == Some(&turn_id) {
                    bail!("Turn already submitted");
                }
                if let Some(queued) = self.queue.iter_mut().find(|p| p.turn_id == turn_id) {
                    queued.content = prompt;
                    self.queue_changed();
                    return Ok(());
                }
                if self.active.is_some() || !self.ready {
                    self.emit(Event::PromptQueued {
                        local_id: self.id(),
                        turn_id: turn_id.clone(),
                        prompt: prompt.clone(),
                    });
                }
                self.queue.push_back(Prompt {
                    turn_id,
                    content: prompt,
                });
                self.queue_changed();
                self.drain()?;
            }
            Command::Steer {
                turn_id, prompt, ..
            } => {
                self.steer(Prompt {
                    turn_id,
                    content: prompt,
                })?;
            }
            Command::SteerQueued { turn_id, .. } => {
                if self.supports_steering() && self.active.is_some() && self.steering.is_none() {
                    if let Some(index) = self.queue.iter().position(|p| p.turn_id == turn_id) {
                        let prompt = self.queue.remove(index).unwrap();
                        self.steer(prompt)?;
                        self.queue_changed();
                    }
                }
            }
            Command::UpdateQueued {
                turn_id, prompt, ..
            } => {
                if prompt.is_empty() {
                    bail!("Queued prompt cannot be empty");
                }
                if let Some(item) = self.queue.iter_mut().find(|p| p.turn_id == turn_id) {
                    item.content = prompt;
                }
                self.queue_changed();
            }
            Command::ClearQueued { .. } => self.cancel_queue("Queued prompt removed"),
            Command::Cancel { .. } | Command::CancelTurn { .. } => {
                self.connection
                    .notify("session/cancel", json!({"sessionId":self.sid()?}))?;
                if let Some((_, cancelled, _)) = &mut self.external_turn {
                    *cancelled = true;
                }
                self.cancel_asks();
                self.emit(Event::CancelRequested {
                    local_id: self.id(),
                    turn_id: self.active.clone(),
                });
            }
            Command::SetConfig {
                config_id, value, ..
            } => {
                let mut params =
                    json!({"sessionId":self.sid()?,"configId":config_id,"value":value});
                if value.is_boolean() {
                    params["type"] = json!("boolean");
                }
                self.request(
                    "session/set_config_option",
                    params,
                    Operation::Other("session/set_config_option".into()),
                )?;
            }
            Command::SetMode { mode_id, .. } => self.request(
                "session/set_mode",
                json!({"sessionId":self.sid()?,"modeId":mode_id}),
                Operation::SetMode(mode_id),
            )?,
            Command::Logout { reply, .. } => {
                let mut pending = PendingLogout(Some(reply));
                if self.capabilities.pointer("/auth/logout").is_none_or(Value::is_null) {
                    pending.finish(Err(rpc_error(-32601, "This agent does not support ACP logout.")));
                } else if let Err(error) = self.request("logout", json!({}), Operation::Logout(pending)) {
                    return Err(error);
                }
            }
            Command::Authenticate { method_id, .. } => {
                let method = self.initialization["authMethods"]
                    .as_array()
                    .and_then(|v| v.iter().find(|m| m["id"] == method_id))
                    .context("Authentication method was not advertised")?;
                if method["type"].as_str().unwrap_or("agent") != "agent" {
                    bail!("This authentication method requires an interactive terminal");
                }
                self.request(
                    "authenticate",
                    json!({"methodId":method_id}),
                    Operation::Authenticate,
                )?;
            }
            Command::Reply {
                request_id, result, ..
            } => {
                let key = request_id.to_string();
                let ask = self
                    .asks
                    .get(&key)
                    .context("Request is no longer pending")?;
                if ask.method == "session/request_permission"
                    && !matches!(
                        result.pointer("/outcome/outcome").and_then(Value::as_str),
                        Some("selected" | "cancelled")
                    )
                {
                    bail!("Invalid permission response");
                }
                if ask.method == "session/request_permission"
                    && result.pointer("/outcome/outcome") == Some(&json!("selected"))
                {
                    let option = result
                        .pointer("/outcome/optionId")
                        .context("Permission option missing")?;
                    if !ask.params["options"]
                        .as_array()
                        .is_some_and(|options| options.iter().any(|o| &o["optionId"] == option))
                    {
                        bail!("Permission option was not offered by agent");
                    }
                }
                let ask = self.asks.remove(&key).unwrap();
                if ask.method == "session/request_permission" {
                    self.permission_decision(&ask.params, &result);
                }
                if ask.method == "fs/write_text_file" {
                    let approved = result["approved"] == true
                        || result.pointer("/outcome/optionId") == Some(&json!("allow"));
                    if approved {
                        self.spawn_fs(ask.id.clone(), ask.method.clone(), ask.params);
                    } else {
                        self.respond_callback(
                            ask.id.clone(),
                            Err(rpc_error(-32800, "File write declined")),
                        )?;
                    }
                } else {
                    self.respond_callback(ask.id.clone(), Ok(result))?;
                }
                self.emit(Event::RequestResolved {
                    local_id: self.id(),
                    request_id: ask.id,
                });
            }
            Command::Fork {
                cwd, message_id, ..
            } => {
                let support = initialized_fork_support(&self.initialization);
                if support == ForkSupport::None {
                    bail!("Agent does not support session forks");
                }
                if message_id.is_some() && support != ForkSupport::Message {
                    bail!("Agent does not support forks at a message");
                }
                let mut params =
                    json!({"sessionId":self.sid()?,"cwd":cwd,"mcpServers":self.start.mcp_servers});
                if let Some(message_id) = message_id {
                    params["_meta"] = json!({"jetbrains":{"air":{"fork":{"version":1,"messageId":message_id,"inclusive":true}}}});
                }
                self.request(
                    "session/fork",
                    params,
                    Operation::Other("session/fork".into()),
                )?;
            }
            Command::ForkAtMessage { cwd, point, .. } => {
                if initialized_fork_support(&self.initialization) != ForkSupport::Message {
                    bail!("Agent does not support forks at a message");
                }
                let params = json!({"sessionId":self.sid()?,"cwd":cwd,"mcpServers":self.start.mcp_servers,"_meta":fork_request_meta(&point)});
                self.request(
                    "session/fork",
                    params,
                    Operation::Other("session/fork".into()),
                )?;
            }
            Command::Call {
                method, mut params, ..
            } => {
                if matches!(
                    method.as_str(),
                    "initialize"
                        | "session/new"
                        | "session/load"
                        | "session/resume"
                        | "session/prompt"
                        | "session/cancel"
                        | "authenticate"
                        | "logout"
                ) {
                    bail!("Use the typed runtime command for {method}");
                }
                if !params.is_object() {
                    bail!("RPC parameters must be an object");
                }
                if (method.starts_with("session/") || method.starts_with("_session/"))
                    && method != "session/list"
                    && params.get("sessionId").is_none()
                {
                    params["sessionId"] = json!(self.sid()?);
                }
                self.request(&method, params, Operation::Other(method.clone()))?;
            }
            Command::RemoveQueued { turn_id, .. } => {
                if let Some(index) = self.queue.iter().position(|p| p.turn_id == turn_id) {
                    self.queue.remove(index);
                    self.fail(Some(turn_id), rpc_error(-32800, "Queued prompt removed"));
                    self.queue_changed();
                }
            }
            Command::MoveQueued { turn_id, index, .. } => {
                if let Some(old) = self.queue.iter().position(|p| p.turn_id == turn_id) {
                    let item = self.queue.remove(old).unwrap();
                    self.queue.insert(index.min(self.queue.len()), item);
                    self.queue_changed();
                }
            }
            _ => {}
        }
        Ok(())
    }
    async fn message(&mut self, message: Value) -> Result<()> {
        if let Some(method) = message["method"].as_str() {
            let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
            if let Some(id) = message.get("id") {
                self.callback(id.clone(), method, params).await?;
            } else if method == "session/update" {
                // Never manufacture a prompt boundary from agent text/status/meta.
                self.receive_update(params)?;
            } else {
                self.receive_update(json!({"sessionId":self.session_id,"update":{"type":"acp.extension_notification","method":method,"params":params}}))?;
            }
            return Ok(());
        }
        let Some(id) = message["id"].as_u64() else {
            return Ok(());
        };
        let Some(pending) = self.pending.remove(&id) else {
            return Ok(());
        };
        if let Some(error) = message.get("error") {
            if let Operation::Logout(mut reply) = pending.operation {
                reply.finish(Err(error.clone()));
                return Ok(());
            }
            if let Operation::CursorConfig(_, mode_applied) = &pending.operation {
                if *mode_applied {
                    self.finish_setup()?;
                    return Ok(());
                }
                bail!(
                    "Cursor stayed in a mode that writes files directly. Backchat did not start the session: {}",
                    error
                );
            }
            if matches!(&pending.operation, Operation::CursorMode(..)) {
                bail!(
                    "Cursor could not enter a mode that prevents unapproved edits: {}",
                    error
                );
            }
            if let Operation::Steer(prompt, active) = pending.operation {
                self.finish_steering(prompt, active, "failed", Some(error.clone()))?;
                return Ok(());
            }
            if let Operation::Setup(ref method) = pending.operation {
                if !is_auth_error(
                    error,
                    self.options.agent_id.as_deref(),
                    &self.initialization,
                ) {
                    if method == "session/resume" {
                        let next = if self.capabilities["loadSession"] == true {
                            "session/load"
                        } else {
                            "session/new"
                        };
                        self.setup_with(next)?;
                        return Ok(());
                    }
                    if method == "session/load" {
                        self.setup_with("session/new")?;
                        return Ok(());
                    }
                }
            }
            let prompt_failed = matches!(&pending.operation, Operation::Prompt(_));
            let turn = match pending.operation {
                Operation::Prompt(turn) => {
                    self.active = None;
                    self.active_content.remove(&turn);
                    self.cancel_asks();
                    Some(turn)
                }
                _ => None,
            };
            if is_auth_error(
                error,
                self.options.agent_id.as_deref(),
                &self.initialization,
            ) {
                self.ready = false;
                self.auth_error = Some(error.clone());
                self.auth_model = if prompt_failed && self.established { current_model(&self.setup_response["configOptions"]) } else { None };
                self.cancel_queue("Authentication is required; queued prompts were not sent");
            }
            self.fail(turn, error.clone());
            self.drain()?;
            return Ok(());
        }
        let result = message
            .get("result")
            .cloned()
            .context("RPC response has neither result nor error")?;
        match pending.operation {
            Operation::Initialize => {
                if result["protocolVersion"] != 1 {
                    bail!(
                        "Agent chose unsupported ACP protocol version {}",
                        result["protocolVersion"]
                    );
                }
                self.capabilities = result["agentCapabilities"].clone();
                self.initialization = result.clone();
                self.emit(Event::Initialized {
                    local_id: self.id(),
                    response: result,
                });
                self.setup()?;
            }
            Operation::Setup(_) => {
                self.setup_response = result.clone();
                if let Some(id) = result["sessionId"].as_str() {
                    self.session_id = Some(id.into());
                }
                self.cursor_gate()?;
            }
            Operation::CursorMode(target, config) => {
                self.setup_response["modes"]["currentModeId"] = json!(target);
                if config {
                    self.request(
                        "session/set_config_option",
                        json!({"sessionId":self.sid()?,"configId":"mode","value":target}),
                        Operation::CursorConfig(target, true),
                    )?;
                } else {
                    self.finish_setup()?;
                }
            }
            Operation::CursorConfig(target, mode_applied) => {
                if let Some(options) = result.get("configOptions").filter(|v| v.is_array()) {
                    self.setup_response["configOptions"] = options.clone();
                }
                let applied =
                    self.setup_response["configOptions"]
                        .as_array()
                        .is_some_and(|options| {
                            options
                                .iter()
                                .any(|o| o["id"] == "mode" && o["currentValue"] == target)
                        });
                if !mode_applied && !applied {
                    bail!(
                        "Cursor stayed in a mode that writes files directly. Backchat did not start the session."
                    );
                }
                self.finish_setup()?;
            }
            Operation::Prompt(turn_id) => {
                self.active = None;
                self.active_content.remove(&turn_id);
                if !matches!(
                    result["stopReason"].as_str(),
                    Some("end_turn" | "max_tokens" | "max_turn_requests" | "refusal" | "cancelled")
                ) {
                    self.fail(
                        Some(turn_id),
                        rpc_error(
                            -32603,
                            "Invalid session/prompt response: missing or unknown stopReason",
                        ),
                    );
                    self.cancel_asks();
                    self.drain()?;
                    return Ok(());
                }
                self.cancel_asks();
                self.emit(Event::TurnComplete {
                    local_id: self.id(),
                    turn_id,
                    result,
                });
                self.drain()?;
            }
            Operation::Steer(prompt, active) => {
                let outcome = result["outcome"].as_str().unwrap_or("failed");
                self.finish_steering(prompt, active, outcome, None)?;
            }
            Operation::Logout(mut reply) => {
                let message = "Logged out. Sign in again to continue.";
                let mut auth = self.setup_response.get("auth").filter(|v| v.is_object()).cloned().unwrap_or_else(|| json!({}));
                auth["status"] = json!("needs-auth");
                auth["message"] = json!(message);
                auth["supportsLogout"] = json!(true);
                let error = json!({"code":-32000,"message":message,"data":{"auth":auth}});
                self.auth_error = Some(error.clone());
                self.auth_model = self.established.then(|| current_model(&self.setup_response["configOptions"])).flatten();
                self.ready = false;
                self.fail(None, error);
                reply.finish(Ok(true));
            }
            Operation::Authenticate => {
                self.emit(Event::Response {
                    local_id: self.id(),
                    method: "authenticate".into(),
                    result,
                });
                self.ready = false;
                self.setup()?;
            }
            Operation::SetMode(mode) => {
                if self.setup_response["modes"].is_object() {
                    self.setup_response["modes"]["currentModeId"] = json!(mode);
                }
                self.emit(Event::Response {
                    local_id: self.id(),
                    method: "session/set_mode".into(),
                    result,
                });
            }
            Operation::Other(method) => {
                if method == "session/set_config_option" {
                    if let Some(options) = result.get("configOptions").filter(|v| v.is_array()) {
                        self.apply_config_options(options.clone());
                    }
                }
                self.emit(Event::Response {
                    local_id: self.id(),
                    method,
                    result,
                });
            }
        }
        Ok(())
    }
    fn apply_config_options(&mut self, options: Value) {
        if self.established && self.auth_error.is_some() {
            if let (Some(before), Some(after)) = (&self.auth_model, current_model(&options)) {
                if *before != after {
                    self.ready = true;
                    self.auth_error = None;
                    self.auth_model = None;
                }
            }
        }
        self.setup_response["configOptions"] = options;
    }
    fn finish_setup(&mut self) -> Result<()> {
        self.ready = true;
        self.established = true;
        self.auth_error = None;
        self.auth_model = None;
        self.emit(Event::SessionReady {
            local_id: self.id(),
            session_id: self.sid()?.into(),
            response: self.setup_response.clone(),
        });
        if self.restarting {
            self.restarting = false;
            let result = json!({"session_id":self.id(),"status":"restarted"});
            self.emit(Event::Response { local_id:self.id(), method:"session/restarted".into(), result:result.clone() });
            if let Some(reply) = self.reconnect_reply.lock().unwrap().take() { let _ = reply.send(Ok(result)); }
        }
        self.drain()
    }
    fn cursor_gate(&mut self) -> Result<()> {
        let cursor = self
            .options
            .agent_id
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_lowercase()
            .contains("cursor");
        let allowed = if self.options.permission_mode.as_deref() == Some("read_only") {
            false
        } else {
            match self.options.permission_policy {
                Some(PermissionPolicy::Ask | PermissionPolicy::AutoRead) => false,
                Some(PermissionPolicy::AutoEdit | PermissionPolicy::AutoAll) => true,
                None => self.options.permission_mode.as_deref() == Some("auto"),
            }
        };
        if !cursor || allowed {
            return self.finish_setup();
        }
        let modes = self.setup_response["modes"]["availableModes"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let options = self.setup_response["configOptions"]
            .as_array()
            .and_then(|o| o.iter().find(|o| o["id"] == "mode"))
            .and_then(|o| o["options"].as_array())
            .cloned()
            .unwrap_or_default();
        let config_ids = options
            .iter()
            .flat_map(|v| std::iter::once(v).chain(v["options"].as_array().into_iter().flatten()))
            .filter_map(|v| v["value"].as_str())
            .collect::<Vec<_>>();
        let target=["ask","plan"].into_iter().find(|target|modes.iter().any(|m|m["id"]==*target)||config_ids.contains(target)).context("Cursor writes files directly in agent mode and does not ask before an edit. This session requires approval, and Cursor did not advertise plan or ask mode, so Backchat did not start it. Pass --approve auto-edit or auto-all, or set permission mode to auto, to opt into those direct edits.")?;
        self.cursor_restricted = true;
        if modes.iter().any(|m| m["id"] == target) {
            self.request(
                "session/set_mode",
                json!({"sessionId":self.sid()?,"modeId":target}),
                Operation::CursorMode(target.into(), config_ids.contains(&target)),
            )
        } else {
            self.request(
                "session/set_config_option",
                json!({"sessionId":self.sid()?,"configId":"mode","value":target}),
                Operation::CursorConfig(target.into(), false),
            )
        }
    }
    fn supports_steering(&self) -> bool {
        self.initialization.pointer("/_meta/steering/supported") == Some(&json!(true))
    }
    fn steer(&mut self, prompt: Prompt) -> Result<()> {
        if prompt.content.is_empty() {
            bail!("Prompt cannot be empty");
        }
        if let Some(active) = self
            .active
            .clone()
            .filter(|_| self.supports_steering() && self.steering.is_none())
        {
            self.request("_session/steering",json!({"sessionId":self.sid()?,"prompt":prompt.content,"_meta":{"steering":{"idleBehavior":"promptRequired"}}}),Operation::Steer(prompt.clone(),active))?;
            self.steering = Some(prompt.turn_id);
        } else {
            self.emit(Event::Steering {
                local_id: self.id(),
                turn_id: prompt.turn_id.clone(),
                active_turn_id: self.active.clone(),
                prompt: prompt.content.clone(),
                outcome: "promptRequired".into(),
                degraded: true,
                error: None,
                canonical: None,
            });
            self.emit(Event::PromptQueued {
                local_id: self.id(),
                turn_id: prompt.turn_id.clone(),
                prompt: prompt.content.clone(),
            });
            self.queue.push_back(prompt);
            self.queue_changed();
            self.drain()?;
        }
        Ok(())
    }
    fn finish_steering(
        &mut self,
        prompt: Prompt,
        active: String,
        outcome: &str,
        error: Option<Value>,
    ) -> Result<()> {
        let outcome = if matches!(
            outcome,
            "injected" | "startedNewTurn" | "promptRequired" | "failed"
        ) {
            outcome
        } else {
            "failed"
        };
        let degraded = matches!(outcome, "failed" | "promptRequired");
        let canonical = steering_fact(
            &self.id(),
            &prompt.turn_id,
            Some(&active),
            &prompt.content,
            outcome,
        );
        self.emit(Event::Steering {
            local_id: self.id(),
            turn_id: prompt.turn_id.clone(),
            active_turn_id: Some(active),
            prompt: prompt.content.clone(),
            outcome: outcome.into(),
            degraded,
            error,
            canonical,
        });
        self.steering = None;
        if outcome == "startedNewTurn" {
            self.active_content
                .insert(prompt.turn_id.clone(), prompt.content.clone());
            self.external_turn = Some((prompt.turn_id.clone(), false, false));
        }
        if degraded {
            self.emit(Event::PromptQueued {
                local_id: self.id(),
                turn_id: prompt.turn_id.clone(),
                prompt: prompt.content.clone(),
            });
            self.queue.push_back(prompt);
            self.queue_changed();
        }
        for update in std::mem::take(&mut self.unclaimed_updates) {
            self.receive_update(update)?;
        }
        if let Some((_, _, saw_activity)) = &mut self.external_turn {
            *saw_activity = true;
        }
        self.drain()
    }
    fn receive_update(&mut self, mut params: Value) -> Result<()> {
        // This is a host enrichment slot, not an ACP notification field.
        // Strip it before any live consumer, including non-persisted runtimes.
        if let Some(object) = params.as_object_mut() { object.remove("openma_event"); }
        if params["update"]["sessionUpdate"] == "subagent_update" {
            if let Some(child) = params["update"]["sessionId"]
                .as_str()
                .filter(|child| self.session_id.as_deref() != Some(*child))
            {
                self.child_sessions.insert(child.into());
            }
        }
        if let (Some(received), Some(current)) =
            (params["sessionId"].as_str(), self.session_id.as_deref())
        {
            if received != current {
                let received = received.to_string();
                if params["update"].is_object() {
                    params["update"]["_openma.acp.notification"] = json!({"session_id":received});
                }
                self.emit(Event::Update {
                    local_id: self.id(),
                    turn_id: self.active.clone(),
                    params,
                    trusted_canonical: None,
                });
                return Ok(());
            }
        }
        match params["update"]["sessionUpdate"].as_str() {
            Some("config_option_update") => {
                if let Some(options) = params["update"]
                    .get("configOptions")
                    .filter(|v| v.is_array())
                {
                    self.apply_config_options(options.clone());
                }
            }
            Some("current_mode_update") => {
                if let Some(mode) = params["update"]
                    .get("currentModeId")
                    .filter(|v| v.is_string())
                {
                    if self.setup_response["modes"].is_object() {
                        self.setup_response["modes"]["currentModeId"] = mode.clone();
                    }
                }
            }
            _ => {}
        }
        if self.active.is_none() && self.steering.is_some() {
            self.unclaimed_updates.push(params);
            return Ok(());
        }
        let turn_id = self
            .active
            .clone()
            .or_else(|| self.external_turn.as_ref().map(|(id, _, _)| id.clone()));
        let mut turn_id = turn_id;
        if let Some(tool) = params.pointer("/update/toolCallId").and_then(Value::as_str) {
            if let Some(owner) = self.tool_turn_owners.get(tool) {
                turn_id = Some(owner.clone());
            } else if let Some(owner) = turn_id.as_ref() {
                self.tool_turn_owners.insert(tool.into(), owner.clone());
            }
        }
        self.emit(Event::Update {
            local_id: self.id(),
            turn_id,
            params: params.clone(),
            trusted_canonical: None,
        });
        if self.cursor_restricted
            && self.active.is_some()
            && params["update"]["sessionUpdate"] == "tool_call"
        {
            let update = &params["update"];
            if let Some(tool) = update["toolCallId"]
                .as_str()
                .or(update["tool_call_id"].as_str())
                .or(update["id"].as_str())
            {
                if !self.permission_decisions.contains(tool)
                    && !should_auto_approve(Some(PermissionPolicy::AutoRead), update)
                {
                    self.connection
                        .notify("session/cancel", json!({"sessionId":self.sid()?}))?;
                    self.fail(self.active.clone(),rpc_error(-32800,"Stopped the turn. Cursor started a non-read tool without approval. A completed tool status does not mean the edit was allowed."));
                }
            }
        }
        // This is the verified Codex adapter extension boundary, not an ACP
        // prompt boundary. It applies only to `startedNewTurn` steering turns.
        let adapter = self
            .initialization
            .pointer("/agentInfo/name")
            .and_then(Value::as_str)
            .unwrap_or("");
        if matches!(adapter, "codex-acp" | "@agentclientprotocol/codex-acp") {
            let update = params["update"]["sessionUpdate"].as_str().unwrap_or("");
            if matches!(
                update,
                "agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "tool_call_update"
            ) || params.pointer("/update/_meta/codex/threadStatus/type")
                == Some(&json!("active"))
            {
                if let Some((_, _, saw_activity)) = &mut self.external_turn {
                    *saw_activity = true;
                }
            }
        }
        if self.active.is_none()
            && self.external_turn.as_ref().is_some_and(|(_, _, saw)| *saw)
            && matches!(adapter, "codex-acp" | "@agentclientprotocol/codex-acp")
            && params.pointer("/update/_meta/codex/threadStatus/type") == Some(&json!("idle"))
        {
            if let Some((turn_id, cancelled, _)) = self.external_turn.take() {
                self.active_content.remove(&turn_id);
                let result = if cancelled {
                    json!({"stopReason":"cancelled"})
                } else {
                    json!({})
                };
                self.emit(Event::TurnComplete {
                    local_id: self.id(),
                    turn_id,
                    result,
                });
                self.drain()?;
            }
        }
        Ok(())
    }
    fn permission_decision(&mut self, params: &Value, result: &Value) {
        if let Some(tool) = params["toolCall"]["toolCallId"].as_str() {
            self.permission_decisions.insert(tool.to_string());
            let outcome = &result["outcome"];
            let mut decision = json!({"outcome":outcome["outcome"]});
            if outcome["outcome"] == "selected" {
                decision["optionId"] = outcome["optionId"].clone();
                if let Some(option) = params["options"].as_array().and_then(|options| {
                    options
                        .iter()
                        .find(|o| o["optionId"] == outcome["optionId"])
                }) {
                    decision["optionKind"] = option["kind"].clone();
                }
            }
            self.emit(Event::PermissionDecision {
                local_id: self.id(),
                tool_call_id: tool.into(),
                decision,
            });
        }
    }
    fn cancel_asks(&mut self) {
        for (_, ask) in self.asks.drain().collect::<Vec<_>>() {
            let result = match ask.method.as_str() {
                "session/request_permission" | "cursor/ask_question" | "cursor/create_plan" => {
                    Ok(json!({"outcome":{"outcome":"cancelled"}}))
                }
                "elicitation/create" => Ok(json!({"action":"cancel"})),
                _ => Err(rpc_error(-32800, "Request cancelled")),
            };
            if ask.method == "session/request_permission" {
                if let Ok(result) = &result {
                    self.permission_decision(&ask.params, result);
                }
            }
            let _ = self.respond_callback(ask.id.clone(), result);
            self.emit(Event::RequestResolved {
                local_id: self.id(),
                request_id: ask.id,
            });
        }
    }
    fn respond_callback(
        &mut self,
        id: Value,
        result: std::result::Result<Value, Value>,
    ) -> Result<()> {
        if let Some((request, method, session, turn_id)) =
            self.callback_traces.remove(&id.to_string())
        {
            let mut update = match &result {
                Ok(value) => {
                    json!({"type":"acp.client_response","requestId":request,"method":method,"result":value})
                }
                Err(error) => {
                    let mut detail = json!({"message":if error["code"]==-32601{"Method not found"}else{error["message"].as_str().unwrap_or("Client callback failed")}});
                    if error["code"].is_number() {
                        detail["code"] = error["code"].clone();
                    }
                    json!({"type":"acp.client_error","requestId":request,"method":method,"error":detail})
                }
            };
            if let Some(session) = session.filter(|s| self.session_id.as_deref() != Some(s)) {
                update["_openma.acp.notification"] = json!({"session_id":session});
            }
            self.emit(Event::Update {
                local_id: self.id(),
                turn_id,
                params: json!({"sessionId":self.session_id,"update":update}),
                trusted_canonical: None,
            });
        }
        self.connection.respond(id, result)
    }
    async fn callback(&mut self, id: Value, method: &str, params: Value) -> Result<()> {
        let request = format!("client-request-{}", self.callback_sequence);
        self.callback_sequence += 1;
        self.callback_traces.insert(
            id.to_string(),
            (
                request.clone(),
                method.into(),
                params["sessionId"].as_str().map(str::to_string),
                self.active.clone(),
            ),
        );
        let mut update = json!({"type":"acp.client_request","requestId":request,"method":method,"params":params});
        if let Some(session) = params["sessionId"]
            .as_str()
            .filter(|s| self.session_id.as_deref() != Some(*s))
        {
            update["_openma.acp.notification"] = json!({"session_id":session});
        }
        self.emit(Event::Update {
            local_id: self.id(),
            turn_id: self.active.clone(),
            params: json!({"sessionId":self.session_id,"update":update}),
            trusted_canonical: None,
        });
        if let Some(sid) = params["sessionId"].as_str() {
            if self.session_id.as_deref().is_some_and(|known| known != sid)
                && !self.child_sessions.contains(sid)
            {
                self.respond_callback(id, Err(rpc_error(-32602, "Unknown session")))?;
                return Ok(());
            }
        }
        let agent = self.options.agent_id.as_deref().unwrap_or_else(|| {
            self.initialization
                .pointer("/agentInfo/name")
                .and_then(Value::as_str)
                .unwrap_or("")
        });
        if matches!(agent, "cursor" | "cursor-acp") && method.starts_with("cursor/") {
            self.receive_update(json!({"sessionId":self.session_id,"update":{"type":"acp.extension_request","method":method,"params":params}}))?;
            if matches!(
                method,
                "cursor/task" | "cursor/update_todos" | "cursor/generate_image"
            ) {
                self.respond_callback(id, Ok(json!({})))?;
                return Ok(());
            }
            if matches!(method, "cursor/ask_question" | "cursor/create_plan") {
                self.asks.insert(
                    id.to_string(),
                    Ask {
                        id: id.clone(),
                        method: method.into(),
                        params: params.clone(),
                    },
                );
                self.emit(Event::Request {
                    local_id: self.id(),
                    request_id: id,
                    method: method.into(),
                    params,
                });
                return Ok(());
            }
        }
        match method {
            "session/request_permission" | "elicitation/create" | "fs/write_text_file" => {
                if method == "session/request_permission"
                    && should_auto_approve(self.options.permission_policy, &params["toolCall"])
                {
                    if let Some(option) = params["options"].as_array().and_then(|options| {
                        options.iter().find(|o| {
                            matches!(o["kind"].as_str(), Some("allow_once" | "allow_always"))
                        })
                    }) {
                        let result =
                            json!({"outcome":{"outcome":"selected","optionId":option["optionId"]}});
                        self.permission_decision(&params, &result);
                        self.respond_callback(id, Ok(result))?;
                        return Ok(());
                    }
                }
                if method == "fs/write_text_file" && self.auto_write(&params) {
                    self.spawn_fs(id, method.into(), params);
                    return Ok(());
                }
                self.asks.insert(
                    id.to_string(),
                    Ask {
                        id: id.clone(),
                        method: method.into(),
                        params: params.clone(),
                    },
                );
                self.emit(Event::Request {
                    local_id: self.id(),
                    request_id: id,
                    method: method.into(),
                    params,
                });
            }
            "fs/read_text_file" => self.spawn_fs(id, method.into(), params),
            "terminal/create" => {
                match Terminal::spawn(
                    &params,
                    &self.start.cwd,
                    self.id(),
                    self.active.clone(),
                    self.events.clone(),
                ) {
                    Ok((terminal_id, terminal)) => {
                        self.terminals.insert(terminal_id.clone(), terminal);
                        self.respond_callback(id, Ok(json!({"terminalId":terminal_id})))?;
                    }
                    Err(error) => {
                        self.respond_callback(id, Err(rpc_error(-32603, error.to_string())))?
                    }
                }
            }
            "terminal/output" | "terminal/wait_for_exit" | "terminal/kill" | "terminal/release" => {
                let terminal_id = params["terminalId"].as_str().unwrap_or("");
                if let Some(terminal) = self.terminals.get(terminal_id) {
                    match method {
                        "terminal/output" => self.respond_callback(id, Ok(terminal.snapshot()))?,
                        "terminal/kill" => {
                            terminal.kill();
                            self.respond_callback(id, Ok(json!({})))?;
                        }
                        "terminal/release" => {
                            terminal.lease.stop("released");
                            self.terminals.remove(terminal_id);
                            self.respond_callback(id, Ok(json!({})))?;
                        }
                        _ => {
                            let mut status = terminal.status.clone();
                            let tx = self.callbacks.clone();
                            tokio::spawn(async move {
                                while status.borrow().is_none() {
                                    if status.changed().await.is_err() {
                                        break;
                                    }
                                }
                                let result = status
                                    .borrow()
                                    .clone()
                                    .ok_or_else(|| rpc_error(-32800, "Terminal released"));
                                let _ = tx.send((id, result));
                            });
                        }
                    }
                } else {
                    self.respond_callback(id, Err(rpc_error(-32602, "Unknown terminal")))?;
                }
            }
            _ => self.respond_callback(
                id,
                Err(rpc_error(
                    -32601,
                    format!("Unsupported client method: {method}"),
                )),
            )?,
        }
        Ok(())
    }
    fn auto_write(&self, params: &Value) -> bool {
        match self.options.permission_policy {
            Some(PermissionPolicy::Ask | PermissionPolicy::AutoRead) => return false,
            Some(PermissionPolicy::AutoEdit | PermissionPolicy::AutoAll) => return true,
            None => {}
        }
        let Some(path) = params["path"]
            .as_str()
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        else {
            return false;
        };
        let resolved = resolved_existing_ancestor(&path);
        std::iter::once(&self.start.cwd)
            .chain(self.options.additional_directories.iter())
            .any(|root| resolved.starts_with(resolved_existing_ancestor(root)))
    }
    fn spawn_fs(&self, id: Value, method: String, params: Value) {
        let sender = self.callbacks.clone();
        tokio::spawn(async move {
            let result = async {
                let path = PathBuf::from(params["path"].as_str().context("Missing file path")?);
                if !path.is_absolute() {
                    bail!("ACP file paths must be absolute");
                }
                if method == "fs/read_text_file" {
                    let content = tokio::fs::read_to_string(&path).await?;
                    let content = if params.get("line").is_some_and(|v| !v.is_null())
                        || params.get("limit").is_some_and(|v| !v.is_null())
                    {
                        let start = params["line"].as_u64().unwrap_or(1).saturating_sub(1) as usize;
                        let limit = params["limit"]
                            .as_u64()
                            .map(|v| v as usize)
                            .unwrap_or(usize::MAX);
                        content
                            .split('\n')
                            .skip(start)
                            .take(limit)
                            .collect::<Vec<_>>()
                            .join("\n")
                    } else {
                        content
                    };
                    Ok::<Value, anyhow::Error>(json!({"content":content}))
                } else {
                    let content = params["content"].as_str().context("Missing file content")?;
                    if let Some(parent) = path.parent() {
                        tokio::fs::create_dir_all(parent).await?;
                    }
                    tokio::fs::write(&path, content).await?;
                    Ok(json!({}))
                }
            }
            .await
            .map_err(|e| rpc_error(-32603, format!("{e:#}")));
            let _ = sender.send((id, result));
        });
    }
}

struct Terminal {
    lease: crate::background_process::Lease,
    output: Arc<Mutex<(String, bool)>>,
    status: watch::Receiver<Option<Value>>,
}
impl Terminal {
    fn spawn(
        params: &Value,
        cwd: &std::path::Path,
        local_id: String,
        turn_id: Option<String>,
        events: EventSink,
    ) -> Result<(String, Self)> {
        let program = params["command"]
            .as_str()
            .context("Terminal command missing")?;
        let args = params["args"]
            .as_array()
            .map(|v| v.iter().filter_map(Value::as_str).collect::<Vec<_>>())
            .unwrap_or_default();
        let mut command = tokio::process::Command::new(program);
        command.args(args).current_dir(
            params["cwd"]
                .as_str()
                .map(std::path::Path::new)
                .unwrap_or(cwd),
        );
        if let Some(env) = params["env"].as_array() {
            for item in env {
                if let (Some(name), Some(value)) = (item["name"].as_str(), item["value"].as_str()) {
                    command.env(name, value);
                }
            }
        }
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn()?;
        let pid = child.id();
        let terminal_id = format!("term-{}", uuid::Uuid::new_v4());
        let limit = params["outputByteLimit"]
            .as_u64()
            .unwrap_or(1_048_576)
            .min(64 * 1024 * 1024) as usize;
        let output = Arc::new(Mutex::new((String::new(), false)));
        let (status_tx, status) = watch::channel(None);
        let (stop, mut stopping) = async_mpsc::unbounded_channel();
        let sequence = Arc::new(std::sync::atomic::AtomicU64::new(1));
        emit_background(
            &events,
            &local_id,
            &turn_id,
            &terminal_id,
            &sequence,
            "started",
            json!({"command":program,"args":params.get("args").cloned().unwrap_or(json!([])),"cwd":params["cwd"].as_str().map(str::to_owned).unwrap_or_else(||cwd.to_string_lossy().into())}),
        );
        let out = read_terminal(
            child.stdout.take().unwrap(),
            output.clone(),
            limit,
            local_id.clone(),
            terminal_id.clone(),
            turn_id.clone(),
            sequence.clone(),
            events.clone(),
        );
        let err = read_terminal(
            child.stderr.take().unwrap(),
            output.clone(),
            limit,
            local_id.clone(),
            terminal_id.clone(),
            turn_id.clone(),
            sequence.clone(),
            events.clone(),
        );
        let lease = crate::background_process::register(
            &terminal_id,
            &local_id,
            params,
            cwd,
            output.clone(),
            status.clone(),
            stop.clone(),
        );
        let reason = lease.reason.clone();
        let tid = terminal_id.clone();
        let process_group = crate::acp::ProcessGroupGuard::new(pid);
        tokio::spawn(async move {
            let _process_group = process_group;
            let result = tokio::select! {status=child.wait()=>status,_=stopping.recv()=>crate::background_process::terminate(&mut child,pid).await};
            _process_group.kill();
            let _ = tokio::time::timeout(Duration::from_millis(100), async {
                let _ = out.await;
                let _ = err.await;
            })
            .await;
            let mut status = match result {
                Ok(status) => {
                    #[cfg(unix)]
                    use std::os::unix::process::ExitStatusExt;
                    #[cfg(unix)]
                    let signal = status.signal().map(crate::background_process::signal_name);
                    #[cfg(not(unix))]
                    let signal: Option<String> = None;
                    json!({"exitCode":status.code(),"signal":signal})
                }
                Err(error) => json!({"exitCode":null,"signal":null,"error":error.to_string()}),
            };
            if let Some(reason) = reason.lock().unwrap().as_ref() {
                status["terminationReason"] = json!(reason);
            }
            let reason = reason.lock().unwrap().clone();
            let phase = if reason.as_deref() == Some("user_kill") {
                "killed"
            } else if reason.is_some() {
                "terminated"
            } else if status["exitCode"] == 0 && status["signal"].is_null() {
                "completed"
            } else if !status["signal"].is_null() {
                "terminated"
            } else {
                "failed"
            };
            let mut patch = json!({"exit_code":status["exitCode"],"signal":status["signal"]});
            if let Some(reason) = reason {
                patch["reason"] = json!(reason)
            } else if !status["signal"].is_null() {
                patch["reason"] = json!("process_signal")
            }
            if let Some(error) = status.get("error") {
                patch["error"] = error.clone();
            }
            emit_background(&events, &local_id, &turn_id, &tid, &sequence, phase, patch);
            let _ = status_tx.send(Some(status.clone()));
            let _ = events.send(Event::TerminalExited {
                local_id,
                terminal_id: tid,
                status,
            });
        });
        Ok((
            terminal_id,
            Self {
                lease,
                output,
                status,
            },
        ))
    }
    fn kill(&self) {
        self.lease.stop("user_kill");
    }
    fn snapshot(&self) -> Value {
        let output = self.output.lock().unwrap();
        let mut value = json!({"output":output.0,"truncated":output.1});
        if let Some(status) = self.status.borrow().as_ref() {
            value["exitStatus"] = status.clone();
        }
        value
    }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        self.lease.stop("session_disposed");
    }
}

fn emit_background(
    events: &EventSink,
    local_id: &str,
    turn_id: &Option<String>,
    process: &str,
    sequence: &std::sync::atomic::AtomicU64,
    phase: &str,
    mut message: Value,
) {
    message["type"] = json!("session.background_process");
    message["session_id"] = json!(local_id);
    message["process_id"] = json!(process);
    message["seq"] = json!(sequence.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
    message["phase"] = json!(phase);
    let _ = events.send(Event::BackgroundProcess {
        local_id: local_id.into(),
        turn_id: turn_id.clone(),
        message,
        canonical: None,
    });
}

fn read_terminal<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
    mut reader: R,
    output: Arc<Mutex<(String, bool)>>,
    limit: usize,
    local_id: String,
    terminal_id: String,
    turn_id: Option<String>,
    sequence: Arc<std::sync::atomic::AtomicU64>,
    events: EventSink,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut buffer = [0u8; 8192];
        let mut carry = Vec::new();
        loop {
            let n = match reader.read(&mut buffer).await {
                Ok(n) => n,
                Err(_) => 0,
            };
            carry.extend_from_slice(&buffer[..n]);
            let valid = match std::str::from_utf8(&carry) {
                Ok(_) => carry.len(),
                Err(e) if e.error_len().is_none() && n != 0 => e.valid_up_to(),
                Err(_) => carry.len(),
            };
            if valid > 0 {
                let text = String::from_utf8_lossy(&carry[..valid]).into_owned();
                carry.drain(..valid);
                {
                    let mut out = output.lock().unwrap();
                    out.0.push_str(&text);
                    if out.0.len() > limit {
                        let mut cut = out.0.len() - limit;
                        while cut < out.0.len() && !out.0.is_char_boundary(cut) {
                            cut += 1;
                        }
                        out.0.drain(..cut);
                        out.1 = true;
                    }
                }
                emit_background(
                    &events,
                    &local_id,
                    &turn_id,
                    &terminal_id,
                    &sequence,
                    "output",
                    json!({"output":text}),
                );
                let _ = events.send(Event::TerminalOutput {
                    local_id: local_id.clone(),
                    terminal_id: terminal_id.clone(),
                    output: text,
                });
            }
            if n == 0 {
                break;
            }
        }
    })
}

fn merge_json(target: &mut Value, source: Value) {
    if let (Some(target), Some(source)) = (target.as_object_mut(), source.as_object()) {
        for (k, v) in source {
            if let Some(existing) = target.get_mut(k) {
                if existing.is_object() && v.is_object() {
                    merge_json(existing, v.clone());
                    continue;
                }
            }
            target.insert(k.clone(), v.clone());
        }
    }
}
fn resolved_existing_ancestor(path: &std::path::Path) -> PathBuf {
    if let Ok(resolved) = std::fs::canonicalize(path) {
        return resolved;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
        return resolved_existing_ancestor(parent).join(name);
    }
    path.to_path_buf()
}
pub fn is_auth_error(error: &Value, agent_id: Option<&str>, initialized: &Value) -> bool {
    let name = agent_id.or_else(|| {
        initialized
            .pointer("/agentInfo/name")
            .and_then(Value::as_str)
    });
    crate::product_events::auth::is_authentication_required(error, name)
}

pub fn should_auto_approve(policy: Option<PermissionPolicy>, tool: &Value) -> bool {
    use PermissionPolicy::*;
    if policy == Some(AutoAll) {
        return true;
    }
    if !matches!(policy, Some(AutoRead | AutoEdit)) {
        return false;
    }
    let label = ["title", "name", "toolName", "tool_name"]
        .iter()
        .filter_map(|key| tool[key].as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let kind = tool["kind"].as_str().unwrap_or("").to_ascii_lowercase();
    static WRITE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static SHELL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static EDIT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let write=WRITE.get_or_init(||regex::Regex::new(r"(?i)\b(edit|write|delete|move|remove|shell|bash|exec|execute|apply_patch|strreplace|notebook)\b").unwrap());
    let shell = SHELL
        .get_or_init(|| regex::Regex::new(r"(?i)\b(shell|bash|exec|execute|terminal)\b").unwrap());
    let edit = EDIT.get_or_init(|| {
        regex::Regex::new(r"(?i)\b(edit|write|delete|move|apply_patch|strreplace)\b").unwrap()
    });
    let read = matches!(kind.as_str(), "read" | "search" | "think") && !write.is_match(&label);
    if policy == Some(AutoRead) {
        return read;
    }
    kind != "execute"
        && !shell.is_match(&label)
        && (read
            || matches!(kind.as_str(), "edit" | "write" | "delete" | "move")
            || edit.is_match(&label))
}

fn current_model(options: &Value) -> Option<Value> {
    options.as_array()?.iter().find(|o|o["category"]=="model"||o["id"]=="model")?
        .get("currentValue").filter(|v|v.as_str().is_some_and(|s|!s.is_empty())).cloned()
}
