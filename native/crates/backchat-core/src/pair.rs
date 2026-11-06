//! Original PairManager's sibling orchestration: sessions remain owned by Runtime.
//! The dedicated pair stream preserves member order and never makes one failed
//! member tear down its surviving siblings.
use crate::{
    acp::{AgentCommand, initialized_fork_support},
    runtime::{Command, Event, RuntimeSender, SessionOptions, StartSession},
    storage::{SessionInput, SessionStore},
};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, mpsc},
};

#[derive(Clone, Debug)]
pub struct PairMember {
    pub session_id: String,
    pub agent_id: String,
    pub agent: AgentCommand,
}
#[derive(Default)]
struct PairState {
    members: Vec<String>,
    pending: HashMap<String, Pending>,
    disposing: bool,
}
#[derive(Default)]
struct Pending {
    agent_id: String,
    cwd: String,
    ready: Option<Value>,
    initialized: Value,
    active_turn: Option<String>,
    exited: bool,
    queued: HashMap<String, Value>,
    hydrated: bool,
}
#[derive(Default)]
struct Index {
    pairs: HashMap<String, PairState>,
    owners: HashMap<String, String>,
    listeners: Vec<mpsc::Sender<Value>>,
}
struct Inner {
    root: PathBuf,
    runtime: RuntimeSender,
    state: Mutex<Index>,
}
#[derive(Clone)]
pub struct PairManager(Arc<Inner>);
impl PairManager {
    pub fn shared(root: &Path, runtime: RuntimeSender) -> Result<Self> {
        static SHARED: OnceLock<Mutex<HashMap<PathBuf, PairManager>>> = OnceLock::new();
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let mut registry = SHARED.get_or_init(Default::default).lock().unwrap();
        if let Some(existing) = registry.get(&root) {
            return Ok(existing.clone());
        }
        let manager = Self::new(&root, runtime)?;
        registry.insert(root, manager.clone());
        Ok(manager)
    }
    pub fn new(root: &Path, runtime: RuntimeSender) -> Result<Self> {
        std::fs::create_dir_all(root)?;
        SessionStore::open(&root.join("sessions.db"))?;
        let mut events = runtime.subscribe();
        let inner = Arc::new(Inner {
            root: root.into(),
            runtime,
            state: Mutex::new(Index::default()),
        });
        let weak = Arc::downgrade(&inner);
        std::thread::Builder::new()
            .name("backchat-pairs".into())
            .spawn(move || {
                while let Some(event) = events.blocking_recv() {
                    let Some(inner) = weak.upgrade() else { break };
                    PairManager(inner).runtime_event(event);
                }
            })?;
        Ok(Self(inner))
    }
    fn store(&self) -> Result<SessionStore> {
        SessionStore::open(&self.0.root.join("sessions.db"))
    }
    pub fn subscribe(&self) -> mpsc::Receiver<Value> {
        let (tx, rx) = mpsc::channel();
        self.0.state.lock().unwrap().listeners.push(tx);
        rx
    }
    pub fn owns(&self, session: &str) -> bool {
        self.0.state.lock().unwrap().owners.contains_key(session)
    }
    pub fn start(
        &self,
        pair_id: &str,
        members: Vec<PairMember>,
        workspace_cwd: Option<PathBuf>,
    ) -> Result<()> {
        let mut state = self.0.state.lock().unwrap();
        if state.pairs.contains_key(pair_id) {
            return Ok(());
        }
        let store = self.store()?;
        store.upsert_pair_session(
            pair_id,
            "",
            workspace_cwd
                .as_ref()
                .map(|p| p.to_string_lossy())
                .as_deref()
                .unwrap_or(""),
        )?;
        let mut pair = PairState::default();
        let mut starts = vec![];
        let settings = crate::settings::SettingsStore::open(&self.0.root)?.snapshot();
        let env = crate::installer::SetupService::new(self.0.root.clone()).spawn_env();
        for mut member in members {
            let mut merged = env.clone();
            merged.extend(member.agent.env);
            member.agent.env = merged;
            let cwd = if let Some(cwd) = &workspace_cwd {
                cwd.clone()
            } else {
                let cwd = self.0.root.join("sessions").join(&member.session_id);
                ensure_managed_cwd(&cwd, &member.session_id)?;
                cwd
            };
            store.upsert_session(&SessionInput {
                id: member.session_id.clone(),
                agent_id: member.agent_id.clone(),
                cwd: cwd.to_string_lossy().into(),
                pair_id: Some(pair_id.into()),
                ..Default::default()
            })?;
            pair.members.push(member.session_id.clone());
            pair.pending.insert(
                member.session_id.clone(),
                Pending {
                    agent_id: member.agent_id.clone(),
                    cwd: cwd.to_string_lossy().into(),
                    ..Default::default()
                },
            );
            state
                .owners
                .insert(member.session_id.clone(), pair_id.into());
            starts.push((
                StartSession {
                    local_id: member.session_id,
                    agent: member.agent,
                    cwd,
                    acp_session_id: None,
                    mcp_servers: settings["mcp_servers"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default(),
                },
                SessionOptions {
                    agent_id: Some(member.agent_id),
                    ..Default::default()
                },
            ));
        }
        state.pairs.insert(pair_id.into(), pair);
        drop(state);
        for (start, options) in starts {
            let local = start.local_id.clone();
            if let Err(error) = self
                .0
                .runtime
                .send(Command::StartConfigured { start, options })
            {
                self.route_session_event(
                    &json!({"type":"session.error","session_id":local,"message":error.to_string()}),
                );
            }
        }
        Ok(())
    }
    pub fn prompt(&self, pair_id: &str, turn_id: &str, text: &str) -> Result<()> {
        let members = {
            let mut state = self.0.state.lock().unwrap();
            match state.pairs.get(pair_id) {
                Some(pair) => pair.members.clone(),
                None => {
                    emit(
                        &mut state,
                        json!({"type":"pair.error","pair_id":pair_id,"member_session_id":"","turn_id":turn_id,"message":"no such pair"}),
                    );
                    return Ok(());
                }
            }
        };
        let store = self.store()?;
        store.touch_pair_session(pair_id)?;
        store.set_pair_title_if_empty(pair_id, &derive_prompt_label(text))?;
        for local_id in members {
            let resume = {
                let mut state = self.0.state.lock().unwrap();
                state
                    .pairs
                    .get_mut(pair_id)
                    .and_then(|p| p.pending.get_mut(&local_id))
                    .is_some_and(|p| {
                        let yes = p.hydrated || p.exited;
                        p.hydrated = false;
                        p.exited = false;
                        yes
                    })
            };
            if resume {
                if let Err(error) = self.resume_member(&local_id) {
                    self.route_session_event(&json!({"type":"session.error","session_id":local_id,"turn_id":turn_id,"message":error.to_string()}));
                    continue;
                }
            }

            self.0.runtime.remember_prompt(
                &local_id,
                turn_id,
                json!({"client_id":turn_id,"text":text,"attachments":[]}),
            )?;
            self.0.runtime.send(Command::Prompt {
                local_id,
                turn_id: turn_id.into(),
                prompt: vec![json!({"type":"text","text":text})],
            })?;
        }
        Ok(())
    }
    fn resume_member(&self, id: &str) -> Result<()> {
        let row = self
            .store()?
            .get_session(id)?
            .ok_or_else(|| anyhow::anyhow!("no such session"))?;
        let settings = crate::settings::SettingsStore::open(&self.0.root)?.snapshot();
        let agent = crate::agents::discover_agents(&self.0.root, &settings)
            .into_iter()
            .find(|a| a.id == row.agent_id)
            .ok_or_else(|| anyhow::anyhow!("Unknown ACP agent: {}", row.agent_id))?;
        if !agent.installed {
            bail!("ACP agent is not installed: {}", row.agent_id)
        }
        let mut env = crate::installer::SetupService::new(self.0.root.clone()).spawn_env();
        env.extend(agent.env);
        self.0.runtime.send(Command::StartConfigured {
            start: StartSession {
                local_id: id.into(),
                agent: AgentCommand {
                    program: agent.command,
                    args: agent.args,
                    env,
                },
                cwd: PathBuf::from(row.cwd),
                acp_session_id: (!row.acp_session_id.is_empty()).then_some(row.acp_session_id),
                mcp_servers: settings["mcp_servers"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            },
            options: SessionOptions {
                agent_id: Some(row.agent_id),
                additional_directories: row
                    .additional_directories
                    .unwrap_or_default()
                    .into_iter()
                    .map(PathBuf::from)
                    .collect(),
                permission_policy: row
                    .permission_policy
                    .and_then(|p| serde_json::from_value(json!(p)).ok()),
                ..Default::default()
            },
        })
    }
    pub fn cancel(&self, pair_id: &str, turn_id: &str) -> Result<()> {
        let members = self
            .0
            .state
            .lock()
            .unwrap()
            .pairs
            .get(pair_id)
            .map(|p| p.members.clone())
            .unwrap_or_default();
        for local_id in members {
            self.0.runtime.send(Command::CancelTurn {
                local_id,
                turn_id: turn_id.into(),
            })?;
        }
        Ok(())
    }
    pub fn dispose(&self, pair_id: &str) -> Result<()> {
        let mut state = self.0.state.lock().unwrap();
        let Some(pair) = state.pairs.get_mut(pair_id) else {
            return Ok(());
        };
        pair.disposing = true;
        let members = pair.members.clone();
        let done = pair.pending.values().all(|p| p.exited);
        if done || members.is_empty() {
            finish_dispose(&mut state, pair_id);
            return Ok(());
        }
        drop(state);
        for local_id in members {
            self.0.runtime.send(Command::Close { local_id })?;
        }
        Ok(())
    }
    pub fn release_member(&self, pair_id: &str, session_id: &str) -> Result<()> {
        let mut state = self.0.state.lock().unwrap();
        let Some(pair) = state.pairs.get_mut(pair_id) else {
            return Ok(());
        };
        let Some(index) = pair.members.iter().position(|id| id == session_id) else {
            return Ok(());
        };
        pair.members.remove(index);
        pair.pending.remove(session_id);
        let empty = pair.members.is_empty();
        state.owners.remove(session_id);
        // Match the source call exactly, including its existing SQL COALESCE semantics.
        self.store()?.upsert_session(&SessionInput {
            id: session_id.into(),
            agent_id: String::new(),
            cwd: String::new(),
            pair_id: None,
            ..Default::default()
        })?;
        if empty {
            state.pairs.remove(pair_id);
            emit(
                &mut state,
                json!({"type":"pair.disposed","pair_id":pair_id}),
            );
        }
        Ok(())
    }
    pub fn announce(&self) {
        let mut state = self.0.state.lock().unwrap();
        let events=state.pairs.iter().filter_map(|(id,p)|{
        if !p.pending.values().all(|m|m.ready.as_ref().is_some_and(|r|r.get("acp_session_id").is_some())){return None}
        Some(json!({"type":"pair.ready","pair_id":id,"members":p.members.iter().map(|sid|{let m=&p.pending[sid];json!({"session_id":sid,"agent_id":m.agent_id,"acp_session_id":m.ready.as_ref().unwrap()["acp_session_id"],"cwd":m.ready.as_ref().unwrap()["cwd"]})}).collect::<Vec<_>>()}))
    }).collect::<Vec<_>>();
        for event in events {
            emit(&mut state, event)
        }
    }
    pub fn hydrate(&self, pair_id: &str) -> Result<bool> {
        let mut state = self.0.state.lock().unwrap();
        if state.pairs.contains_key(pair_id) {
            return Ok(true);
        }
        let members = self.store()?.list_pair_members(pair_id)?;
        if members.is_empty() {
            return Ok(false);
        }
        let mut pair = PairState::default();
        for m in members {
            pair.members.push(m.id.clone());
            state.owners.insert(m.id.clone(), pair_id.into());
            pair.pending.insert(
                m.id,
                Pending {
                    agent_id: m.agent_id,
                    cwd: m.cwd,
                    hydrated: true,
                    ..Default::default()
                },
            );
        }
        state.pairs.insert(pair_id.into(), pair);
        Ok(true)
    }
    /// Exact original transport tee; lossless metadata survives every routed branch.
    pub fn route_session_event(&self, message: &Value) -> bool {
        let Some(session) = message["session_id"].as_str() else {
            return false;
        };
        let mut state = self.0.state.lock().unwrap();
        let Some(id) = state.owners.get(session).cloned() else {
            return false;
        };
        let Some(pair) = state.pairs.get_mut(&id) else {
            return true;
        };
        let kind = message["type"].as_str().unwrap_or("");
        let event = match kind {
            "session.ready" => {
                if let Some(pending) = pair.pending.get_mut(session) {
                    let mut ready = message.clone();
                    ready.as_object_mut().unwrap().remove("type");
                    pending.ready = Some(ready);
                }
                if !pair.pending.values().all(|m| m.ready.is_some()) {
                    return true;
                }
                json!({"type":"pair.ready","pair_id":id,"members":pair.members.iter().map(|sid|pair.pending[sid].ready.clone().unwrap()).collect::<Vec<_>>()})
            }
            "session.event" => {
                let mut v = json!({"type":"pair.event","pair_id":id,"member_session_id":session,"event":message["event"]});
                for key in ["turn_id", "openma_event"] {
                    if let Some(value) = message.get(key) {
                        v[key] = value.clone()
                    }
                }
                v
            }
            "session.complete" | "session.error" => {
                let mut v = message.clone();
                let o = v.as_object_mut().unwrap();
                o.remove("session_id");
                o.insert(
                    "type".into(),
                    json!(if kind == "session.complete" {
                        "pair.complete"
                    } else {
                        "pair.error"
                    }),
                );
                o.insert("pair_id".into(), json!(id));
                o.insert("member_session_id".into(), json!(session));
                v
            }
            "session.prompt_accepted" => return true,
            "session.disposed" => {
                json!({"type":"pair.error","pair_id":id,"member_session_id":session,"message":"session disposed"})
            }
            _ => {
                json!({"type":"pair.session_event","pair_id":id,"member_session_id":session,"session_event":message})
            }
        };
        emit(&mut state, event);
        true
    }
    fn runtime_event(&self, event: Event) {
        let Some(session) = event.local_id().map(str::to_string) else {
            return;
        };
        let mut state = self.0.state.lock().unwrap();
        let Some(pair_id) = state.owners.get(&session).cloned() else {
            return;
        };
        let Some(pair) = state.pairs.get_mut(&pair_id) else {
            return;
        };
        let Some(member) = pair.pending.get_mut(&session) else {
            return;
        };
        let message = match event {
            Event::Initialized { response, .. } => {
                member.initialized = response;
                return;
            }
            Event::SessionReady {
                session_id,
                response,
                ..
            } => {
                let init = &member.initialized;
                let caps = &init["agentCapabilities"];
                let fork = initialized_fork_support(init);
                let mut v = json!({"type":"session.ready","session_id":session,"acp_session_id":session_id,"agent_id":member.agent_id,"cwd":member.cwd,"config_options":response["configOptions"],"modes":response["modes"],"protocol_version":init["protocolVersion"],"agent_info":init["agentInfo"],"agent_capabilities":caps,"initialize_meta":init["_meta"],"session_setup_meta":response["_meta"],"fork_support":fork_support_description(init),"supports_session_fork":fork!=crate::acp::ForkSupport::None});
                if let Some(c) = response.get("openma_event") {
                    v["openma_event"] = c.clone();
                }
                for (name, key) in [
                    ("supports_session_list", "list"),
                    ("supports_session_close", "close"),
                    ("supports_session_resume", "resume"),
                    ("supports_session_delete", "delete"),
                ] {
                    v[name] = json!(!caps["sessionCapabilities"][key].is_null());
                }
                v["supports_additional_directories"] =
                    json!(!caps["sessionCapabilities"]["additionalDirectories"].is_null());
                v["supports_logout"] = json!(!caps["auth"]["logout"].is_null());
                v["supports_providers"] = json!(!caps["providers"].is_null());
                v["supports_nes"] = json!(!caps["nes"].is_null());
                v["supports_steering"] = json!(init["_meta"]["steering"]["supported"] == true);
                v["additional_directories"] = json!([]);
                if v["config_options"].is_null() {
                    v["config_options"] = json!([])
                }
                for key in ["modes", "protocol_version", "agent_info"] {
                    if v[key].is_null() {
                        v.as_object_mut().unwrap().remove(key);
                    }
                }
                v
            }
            Event::Update {
                turn_id, params, ..
            } => {
                let mut v = json!({"type":"session.event","session_id":session,"event":params.get("update").unwrap_or(&params)});
                if let Some(turn) = turn_id {
                    v["turn_id"] = json!(turn)
                }
                if let Some(c) = params.get("openma_event") {
                    v["openma_event"] = c.clone()
                }
                v
            }
            Event::TurnStarted { turn_id, .. } => {
                member.active_turn = Some(turn_id.clone());
                json!({"type":"session.prompt_accepted","session_id":session,"turn_id":turn_id})
            }
            Event::TurnComplete {
                turn_id, result, ..
            } => {
                member.active_turn = None;
                let mut v = json!({"type":if result["stopReason"]=="cancelled"{"session.cancelled"}else{"session.complete"},"session_id":session,"turn_id":turn_id,"stop_reason":result["stopReason"]});
                if let Some(meta) = result.get("_meta") {
                    v["meta"] = meta.clone();
                }
                for key in ["usage", "openma_event"] {
                    if let Some(value) = result.get(key) {
                        v[key] = value.clone()
                    }
                }
                v
            }
            Event::Error { turn_id, error, .. } => {
                member.active_turn = None;
                if member.ready.is_none() && turn_id.is_none() {
                    member.exited = true;
                }
                let auth = &crate::product_events::auth::is_authentication_required(
                    &error,
                    Some(&member.agent_id),
                );
                let mut v = json!({"type":"session.error","session_id":session,"message":crate::product_events::auth::sanitize_message(error["message"].as_str().unwrap_or("Session error"))});
                if let Some(details) = crate::product_events::auth::session_error_details(&error) {
                    v["error_details"] = details;
                }
                if *auth {
                    v["code"] = json!("auth_required");
                    v["agent_id"] = json!(member.agent_id);
                }

                if let Some(turn) = turn_id {
                    v["turn_id"] = json!(turn)
                }
                v
            }
            Event::Exited { .. } => {
                member.exited = true;
                json!({"type":"session.disposed","session_id":session})
            }
            Event::BackgroundProcess {
                mut message,
                canonical,
                ..
            } => {
                if let Some(c) = canonical {
                    message["openma_event"] = c
                }
                message
            }
            Event::PromptQueued {
                turn_id, prompt, ..
            } => {
                member.queued.entry(turn_id.clone()).or_insert_with(||json!({"turn_id":turn_id,"text":prompt.iter().filter_map(|p|p["text"].as_str()).collect::<Vec<_>>().join("\n"),"created_at":chrono::Utc::now().timestamp_millis()}));
                return;
            }
            Event::QueueChanged { turn_ids, .. } => {
                member.queued.retain(|id, _| turn_ids.contains(id));
                json!({"type":"session.queue_update","session_id":session,"mode":"single","active_turn_id":member.active_turn,"queued":turn_ids.iter().filter_map(|id|member.queued.get(id)).collect::<Vec<_>>()})
            }
            Event::CancelRequested { turn_id, .. } => {
                let mut v = json!({"type":"session.cancel_requested","session_id":session});
                if let Some(id) = turn_id {
                    v["turn_id"] = json!(id)
                }
                v
            }
            Event::Steering {
                turn_id,
                active_turn_id,
                prompt,
                outcome,
                degraded,
                error,
                canonical,
                ..
            } => {
                let mut v = json!({"type":"session.steering","session_id":session,"turn_id":turn_id,"active_turn_id":active_turn_id,"text":prompt.iter().filter_map(|p|p["text"].as_str()).collect::<Vec<_>>().join("\n"),"content":prompt,"prompt_intent":"steer","requested_delivery":"llm_boundary","effective_delivery":if degraded{"turn_boundary"}else{"llm_boundary"},"delivery_degraded":degraded,"outcome":outcome});
                if let Some(error) = error {
                    v["error"] = json!(error["message"].as_str().unwrap_or("Steering failed"));
                }
                if let Some(c) = canonical {
                    v["openma_event"] = c
                }
                v
            }
            Event::Stderr { .. }
            | Event::TerminalOutput { .. }
            | Event::TerminalExited { .. }
            | Event::PermissionDecision { .. }
            | Event::SnapshotState { .. }
            | Event::Request { .. }
            | Event::RequestResolved { .. }
            | Event::Response { .. } => return,
        };
        let done = pair.disposing && pair.pending.values().all(|m| m.exited);
        drop(state);
        self.route_session_event(&message);
        if done {
            finish_dispose(&mut self.0.state.lock().unwrap(), &pair_id);
        }
    }
}
pub fn fork_support_description(initialized: &Value) -> Value {
    let support = initialized_fork_support(initialized);
    let caps = &initialized["agentCapabilities"];
    let (reason, message, source) = if caps.is_null() {
        (
            "not-initialized",
            "This agent has not reported whether it can fork a session.",
            None,
        )
    } else if support == crate::acp::ForkSupport::None {
        (
            "session-fork-not-advertised",
            "This agent does not support forking a session.",
            None,
        )
    } else if support == crate::acp::ForkSupport::Message {
        if caps.pointer("/_meta/jetbrains/air/fork").is_some() {
            (
                "message-fork-advertised",
                "This agent can fork from a specific message.",
                Some("capability"),
            )
        } else {
            (
                "message-fork-verified-adapter",
                "This agent can fork from a specific message.",
                Some("verified-adapter"),
            )
        }
    } else if caps.pointer("/_meta/jetbrains/air/fork").is_some() {
        (
            "message-fork-capability-invalid",
            "This agent advertised a message fork capability this client does not recognize.",
            None,
        )
    } else {
        (
            "message-fork-not-advertised",
            "This agent can fork the whole session but not from a specific message.",
            None,
        )
    };
    let mut v = json!({"level":support,"reason":reason,"message":message});
    if let Some(source) = source {
        v["messageFork"] = json!({"version":1,"inclusive":true,"source":source});
    }
    v
}
fn emit(state: &mut Index, event: Value) {
    state
        .listeners
        .retain(|sink| sink.send(event.clone()).is_ok())
}
fn finish_dispose(state: &mut Index, id: &str) {
    if let Some(pair) = state.pairs.remove(id) {
        for sid in pair.members {
            state.owners.remove(&sid);
        }
        emit(state, json!({"type":"pair.disposed","pair_id":id}));
    }
}
fn ensure_managed_cwd(cwd: &Path, id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 200
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        || id.starts_with('.')
    {
        bail!("Invalid session id for a task workspace")
    };
    std::fs::create_dir_all(cwd)?;
    if !cwd.join(".git").exists() {
        let mut command = std::process::Command::new("git");
        command
            .args(["init", "--quiet", "--initial-branch=main", "--template="])
            .arg(cwd);
        for (key, _) in std::env::vars().filter(|(k, _)| k.starts_with("GIT_")) {
            command.env_remove(key);
        }
        match command.status() {
            Ok(status) if !status.success() => bail!(
                "Could not initialize the task's Git repository. Check that the workspace is writable."
            ),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}
pub fn derive_prompt_label(text: &str) -> String {
    let text = text.trim();
    let first = text.split('\n').next().unwrap_or("").trim_end_matches('\r');
    let utf = first.encode_utf16().collect::<Vec<_>>();
    if utf.len() <= 40 {
        first.into()
    } else {
        format!("{}…", String::from_utf16_lossy(&utf[..39]).trim_end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Runtime;
    #[test]
    fn original_twenty_transport_shapes_preserve_all_canonical_fields() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../tests/fixtures/pair-oracle.json")).unwrap();
        let runtime = Runtime::new().unwrap();
        for case in cases {
            let root = tempfile::tempdir().unwrap();
            let mut index = Index::default();
            let mut pair = PairState::default();
            for (sid, agent) in [("a", "one"), ("b", "two")] {
                pair.members.push(sid.into());
                pair.pending.insert(
                    sid.into(),
                    Pending {
                        agent_id: agent.into(),
                        cwd: "/repo".into(),
                        ..Default::default()
                    },
                );
                index.owners.insert(sid.into(), "pair".into());
            }
            index.pairs.insert("pair".into(), pair);
            let manager = PairManager(Arc::new(Inner {
                root: root.path().into(),
                runtime: runtime.sender(),
                state: Mutex::new(index),
            }));
            let rx = manager.subscribe();
            let consumed = case["input"]
                .as_array()
                .unwrap()
                .iter()
                .map(|input| manager.route_session_event(input))
                .collect::<Vec<_>>();
            assert_eq!(json!(consumed), case["consumed"], "{}", case["kind"]);
            assert_eq!(
                json!(rx.try_iter().collect::<Vec<_>>()),
                case["events"],
                "{}",
                case["kind"]
            );
            assert!(
                !manager
                    .route_session_event(&json!({"type":"session.event","session_id":"unknown"}))
            );
        }
    }
    #[test]
    fn source_label_uses_first_line_and_utf16_limit() {
        assert_eq!(derive_prompt_label("  Hello\r\nsecond  "), "Hello");
        assert_eq!(
            derive_prompt_label(&"a".repeat(41)),
            format!("{}…", "a".repeat(39))
        );
        assert_eq!(derive_prompt_label(" \n "), "");
    }
}

#[cfg(test)]
mod fork_oracle {
    use super::*;
    #[test]
    fn original_capability_messages_and_verified_adapter_versions() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../tests/fixtures/pair-fork-oracle.json")).unwrap();
        for case in cases {
            assert_eq!(
                fork_support_description(&case["input"]),
                case["result"],
                "{}",
                case["input"]
            );
        }
    }
}
