//! Original SideChatPanel/newSideDraft/newMainForkDraft and persisted task rail.
use super::*;
use backchat_core::acp::{ForkPoint, ForkSupport, initialized_fork_support};
use serde::{Deserialize, Serialize};
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct SideSession {
    id: String,
    parent: String,
    agent: String,
    cwd: String,
    #[serde(default)]
    acp: String,
    #[serde(default)]
    parent_acp: String,
    #[serde(default)]
    fork: bool,
    point: Option<ForkPoint>,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    title: String,
    project: Option<String>,
    #[serde(default)]
    directories: Vec<String>,
    #[serde(default)]
    config: Vec<Value>,
    #[serde(default)]
    commands: Vec<Value>,
    #[serde(default)]
    native: Value,
}
#[derive(Clone, Serialize, Deserialize, Default)]
struct Bucket {
    #[serde(default)]
    tabs: Vec<String>,
    active: Option<String>,
    #[serde(default)]
    expanded: bool,
}
pub(super) struct SideChats {
    pub visible: bool,
    rows: HashMap<String, SideSession>,
    buckets: HashMap<String, Bucket>,
    inputs: HashMap<String, Entity<TextInput>>,
    scrolls: HashMap<String, ScrollHandle>,
    attachments: HashMap<String, Vec<PathBuf>>,
    turns: HashMap<String, Vec<Value>>,
    loaded: HashSet<String>,
    root: PathBuf,
    restored: bool,
}
impl SideChats {
    pub(super) fn new(root: &std::path::Path, _cx: &mut Context<Backchat>) -> Self {
        let saved = std::fs::read(root.join("backchat-native-side-chats.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .unwrap_or(Value::Null);
        Self {
            visible: false,
            rows: serde_json::from_value(saved["rows"].clone()).unwrap_or_default(),
            buckets: serde_json::from_value(saved["buckets"].clone()).unwrap_or_default(),
            inputs: HashMap::new(),
            scrolls: HashMap::new(),
            attachments: HashMap::new(),
            turns: HashMap::new(),
            loaded: HashSet::new(),
            root: root.into(),
            restored: false,
        }
    }
    pub(super) fn apply_theme(&self, t: Theme, cx: &mut Context<Backchat>) {
        for input in self.inputs.values() {
            input.update(cx, |i, cx| {
                i.foreground = t.fg;
                i.hint = t.subtle;
                cx.notify();
            });
        }
    }
    fn save(&self) {
        let path = self.root.join("backchat-native-side-chats.json");
        if let Ok(bytes) =
            serde_json::to_vec(&json!({"version":1,"rows":self.rows,"buckets":self.buckets}))
        {
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(tmp, path);
            }
        }
    }
}
impl Backchat {
    pub(super) fn is_side_session(&self, id: &str) -> bool {
        self.side_chats
            .rows
            .get(id)
            .is_some_and(|r| r.kind != "main")
    }
    pub(super) fn side_chat_session_options(&self, id: &str, options: &mut SessionOptions) {
        if let Some(row) = self.side_chats.rows.get(id) {
            options.additional_directories = row.directories.iter().map(PathBuf::from).collect();
            if row.acp.is_empty() && row.fork {
                options.fork_from_session_id = Some(row.parent_acp.clone());
                options.fork_point = row.point.clone();
            }
        }
    }
    fn save_side_chats(&self) {
        self.side_chats.save();
        if let Some(store) = &self.store {
            for (parent, bucket) in &self.side_chats.buckets {
                let previous = store
                    .list_side_workspaces()
                    .ok()
                    .and_then(|rows| rows.into_iter().find(|r| &r.task_id == parent))
                    .and_then(|r| serde_json::from_str::<Value>(&r.state_json).ok());
                let mut snapshot=previous.unwrap_or_else(||json!({"version":1,"artifacts":{"files":[],"services":[],"sources":[]},"subagents":[]}));
                let mut tabs = snapshot["tabs"].as_array().cloned().unwrap_or_default();
                tabs.retain(|t| t["type"] != "chat" && t["type"] != "subagent");
                for id in &bucket.tabs {
                    if let Some(row) = self.side_chats.rows.get(id) {
                        tabs.push(json!({"id":id,"type":if row.kind=="subagent"{"subagent"}else{"chat"},"payload":id,"label":row.title}));
                    }
                }
                snapshot["tabs"] = json!(tabs);
                snapshot["activeTabId"] = json!(bucket.active);
                snapshot["sideSessions"]=json!(bucket.tabs.iter().filter_map(|id|self.side_chats.rows.get(id)).map(|r|json!({"row":{"id":r.id,"agent_id":r.agent,"cwd":r.cwd,"acp_session_id":r.acp,"label":r.title,"kind":"side","sideKind":if r.kind=="subagent"{"subagent"}else{"chat"},"status":"ready","sideParent":{"parentSessionId":r.parent,"parentAcpSessionId":r.parent_acp,"inheritance":if r.fork{"fork"}else{"fresh"}},"configOptions":r.config,"availableCommands":r.commands},"turns":self.side_chats.turns.get(&r.id).cloned().unwrap_or_default()})).collect::<Vec<_>>());
                let _ = store.save_side_workspace(parent, &snapshot.to_string());
            }
        }
    }
    fn ensure_side_input(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.side_chats.inputs.contains_key(id) {
            return;
        }
        let input = cx.new(|cx| TextInput::new("Ask anything…", true, cx));
        let key = id.to_string();
        cx.subscribe(&input, move |s, _, ev, cx| match ev {
            InputEvent::Submit { queue } => s.send_side(&key, *queue, cx),
            InputEvent::Changed(text) => {
                s.drafts.insert(key.clone(), text.clone());
                s.save_drafts();
                cx.notify();
            }
            _ => {}
        })
        .detach();
        let text = self.drafts.get(id).cloned().unwrap_or_default();
        let t = self.theme;
        input.update(cx, |i, cx| {
            i.set_text(text, cx);
            i.foreground = t.fg;
            i.hint = t.subtle;
        });
        self.side_chats.inputs.insert(id.into(), input);
        self.side_chats
            .scrolls
            .insert(id.into(), ScrollHandle::new());
    }
    pub(super) fn poll_side_chats(&mut self, cx: &mut Context<Self>) {
        if self.side_chats.restored {
            return;
        }
        self.side_chats.restored = true;
        // Read source version-1 workspace snapshots without discarding unknown tabs/artifacts.
        if let Some(store) = &self.store {
            for snapshot in store.list_side_workspaces().unwrap_or_default() {
                let Ok(v) = serde_json::from_str::<Value>(&snapshot.state_json) else {
                    continue;
                };
                if v["version"] != 1 {
                    continue;
                }
                for side in v["sideSessions"].as_array().into_iter().flatten() {
                    let r = &side["row"];
                    let Some(id) = r["id"].as_str() else { continue };
                    if self.side_chats.rows.contains_key(id) {
                        continue;
                    }
                    let parent = r["sideParent"]["parentSessionId"]
                        .as_str()
                        .unwrap_or(&snapshot.task_id);
                    let row = SideSession {
                        id: id.into(),
                        parent: parent.into(),
                        agent: r["agent_id"].as_str().unwrap_or("").into(),
                        cwd: r["cwd"].as_str().unwrap_or("").into(),
                        acp: r["acp_session_id"].as_str().unwrap_or("").into(),
                        parent_acp: r["sideParent"]["parentAcpSessionId"]
                            .as_str()
                            .unwrap_or("")
                            .into(),
                        fork: r["sideParent"]["inheritance"] == "fork",
                        kind: r["sideKind"].as_str().unwrap_or("chat").into(),
                        title: r["label"].as_str().unwrap_or("").into(),
                        config: r["configOptions"].as_array().cloned().unwrap_or_default(),
                        commands: r["availableCommands"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default(),
                        ..Default::default()
                    };
                    self.side_chats.rows.insert(id.into(), row);
                    let bucket = self.side_chats.buckets.entry(parent.into()).or_default();
                    if !bucket.tabs.iter().any(|t| t == id) {
                        bucket.tabs.push(id.into());
                    }
                    if v["activeTabId"] == id {
                        bucket.active = Some(id.into());
                    }
                    self.side_chats.turns.insert(
                        id.into(),
                        side["turns"].as_array().cloned().unwrap_or_default(),
                    );
                }
            }
        }
        for id in self.side_chats.rows.keys().cloned().collect::<Vec<_>>() {
            self.ensure_side_input(&id, cx);
            self.load_side_history(&id);
        }
    }
    fn load_side_history(&mut self, id: &str) {
        if !self.side_chats.loaded.insert(id.into()) {
            return;
        }
        let history = self
            .store
            .as_ref()
            .and_then(|s| s.load_history(id).ok())
            .unwrap_or_default();
        let mut chat = Chat::default();
        if let Some(row) = self.side_chats.rows.get(id) {
            chat.config = row.config.clone();
            chat.commands = row.commands.clone();
            chat.session_id = row.acp.clone();
            if row.fork {
                if let Some(parent) = self.chats.get(&row.parent) {
                    chat.messages = parent.messages.clone();
                    if let Some(point) = &row.point {
                        let included = self
                            .side_chats
                            .turns
                            .get(&row.parent)
                            .map(|t| backchat_core::side_sessions::fork_points(t))
                            .unwrap_or_default();
                        if let Some((turn, _)) = included
                            .iter()
                            .find(|(_, p)| p.message_id == point.message_id)
                        {
                            if let Some(index) = chat.messages.iter().rposition(|m| &m.key == turn)
                            {
                                chat.messages.truncate(index + 1);
                            }
                        }
                    }
                    for m in &mut chat.messages {
                        m.detail["inherited"] = json!(true);
                    }
                }
            }
        }
        for e in history {
            if let Ok(v) = serde_json::from_str::<Value>(&e.data) {
                replay(&mut chat, &e.r#type, &v);
                self.record_side_turn(id, &e.r#type, &v, e.ts);
            }
        }
        if chat.messages.is_empty() {
            for t in self.side_chats.turns.get(id).cloned().unwrap_or_default() {
                let turn = t["id"].as_str().unwrap_or("");
                begin_turn(
                    &mut chat,
                    turn,
                    t["promptText"].as_str().unwrap_or(""),
                    json!({}),
                );
                for e in t["events"].as_array().into_iter().flatten() {
                    project(&mut chat, turn, e.get("payload").unwrap_or(e).clone());
                }
            }
        }
        self.chats.entry(id.into()).or_insert(chat);
    }
    fn record_side_turn(&mut self, id: &str, kind: &str, value: &Value, at: i64) {
        let turns = self.side_chats.turns.entry(id.into()).or_default();
        if kind == "user_prompt" {
            let turn = value["turn_id"].as_str().unwrap_or("");
            if !turns.iter().any(|t| t["id"] == turn) {
                turns.push(json!({"id":turn,"startedAt":at,"status":"running","promptText":value["text"],"events":[]}));
            }
        } else if kind == "turn_started" {
            let turn = value["turn_id"].as_str().unwrap_or("");
            if !turns.iter().any(|t| t["id"] == turn) {
                turns.push(json!({"id":turn,"startedAt":at,"status":"running","events":[]}));
            }
        } else if let Some(turn) = turns.last_mut() {
            if kind == "turn_complete" {
                turn["status"] = json!(if value["stopReason"] == "cancelled" {
                    "cancelled"
                } else {
                    "complete"
                });
            } else if kind == "turn_error" {
                turn["status"] = json!("error");
            } else if let Some(events) = turn["events"].as_array_mut() {
                events.push(json!({"payload":value}));
            }
        }
    }
    pub(super) fn side_chat_event(&mut self, event: &Event, cx: &mut Context<Self>) {
        let Some(id) = event.local_id().map(str::to_string) else {
            return;
        };
        match event {
            Event::SessionReady { session_id, .. } => {
                if let Some(row) = self.side_chats.rows.get_mut(&id) {
                    row.acp = session_id.clone();
                    self.save_side_chats();
                }
            }
            Event::TurnStarted {
                turn_id, prompt, ..
            } => {
                let text = prompt
                    .iter()
                    .filter_map(|p| p["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                self.record_side_turn(
                    &id,
                    "user_prompt",
                    &json!({"turn_id":turn_id,"text":text}),
                    chrono::Utc::now().timestamp_millis(),
                );
            }
            Event::Update { params, .. } => {
                let u = params.get("update").unwrap_or(params);
                self.record_side_turn(
                    &id,
                    u["sessionUpdate"].as_str().unwrap_or("update"),
                    u,
                    chrono::Utc::now().timestamp_millis(),
                );
            }
            Event::TurnComplete { result, .. } => {
                self.record_side_turn(
                    &id,
                    "turn_complete",
                    result,
                    chrono::Utc::now().timestamp_millis(),
                );
                self.save_side_chats();
            }
            _ => {}
        }
        if let Some(scroll) = self.side_chats.scrolls.get(&id) {
            scroll.scroll_to_bottom();
        }
        cx.notify();
    }
    fn parent_profile(&self, parent: &str) -> Option<SideSession> {
        let row = self
            .sessions
            .iter()
            .find(|s| s.id == parent)
            .cloned()
            .or_else(|| self.store.as_ref()?.get_session(parent).ok().flatten())?;
        let chat = self.chats.get(parent);
        let supports = chat
            .map(|c| initialized_fork_support(&c.initialized))
            .unwrap_or(ForkSupport::None);
        Some(SideSession {
            parent: parent.into(),
            agent: row.agent_id,
            cwd: row.cwd,
            parent_acp: row.acp_session_id.clone(),
            fork: supports != ForkSupport::None && !row.acp_session_id.is_empty(),
            project: row.project_id,
            directories: row.additional_directories.unwrap_or_default(),
            config: chat.map(|c| c.config.clone()).unwrap_or_default(),
            commands: chat.map(|c| c.commands.clone()).unwrap_or_default(),
            ..Default::default()
        })
    }
    pub(super) fn open_side_chat(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(mut row) = self.parent_profile(&self.active) else {
            return;
        };
        row.id = format!("side-{}", Uuid::new_v4());
        row.kind = "chat".into();
        row.title = self.tr("Side chat", "侧边会话").into();
        let id = row.id.clone();
        self.side_chats.rows.insert(id.clone(), row);
        let bucket = self
            .side_chats
            .buckets
            .entry(self.active.clone())
            .or_default();
        bucket.tabs.push(id.clone());
        bucket.active = Some(id.clone());
        self.side_chats.visible = true;
        self.browser_panel.visible = false;
        self.right = false;
        self.popup = None;
        self.ensure_side_input(&id, cx);
        self.load_side_history(&id);
        self.save_side_chats();
        w.focus(&self.side_chats.inputs[&id].read(cx).focus);
        cx.notify();
    }
    pub(super) fn show_side_launcher(&mut self, cx: &mut Context<Self>) {
        self.side_chats.visible = true;
        self.side_chats
            .buckets
            .entry(self.active.clone())
            .or_default()
            .active = None;
        self.browser_panel.visible = false;
        self.right = false;
        self.popup = None;
        cx.notify();
    }
    fn ensure_fork_history(&mut self, id: &str) {
        if self.side_chats.turns.contains_key(id) {
            return;
        }
        if let Some(store) = &self.store {
            if let Ok(history) = store.load_history(id) {
                for e in history {
                    if let Ok(v) = serde_json::from_str::<Value>(&e.data) {
                        self.record_side_turn(id, &e.r#type, &v, e.ts);
                    }
                }
            }
        }
    }
    pub(super) fn can_fork_turn(&self, turn: &str) -> bool {
        let Some(chat) = self.chats.get(&self.active) else {
            return false;
        };
        if initialized_fork_support(&chat.initialized) != ForkSupport::Message {
            return false;
        }
        self.side_chats
            .turns
            .get(&self.active)
            .is_some_and(|t| backchat_core::side_sessions::fork_points(t).contains_key(turn))
    }
    pub(super) fn fork_turn(&mut self, turn: String, w: &mut Window, cx: &mut Context<Self>) {
        self.fork_turn_with_prompt(turn, None, w, cx)
    }
    pub(super) fn fork_turn_with_prompt(
        &mut self,
        turn: String,
        prompt: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.active.clone();
        self.ensure_fork_history(&id);
        let point = self
            .side_chats
            .turns
            .get(&id)
            .and_then(|t| backchat_core::side_sessions::fork_points(t).remove(&turn));
        if !self.can_fork_turn(&turn) || point.is_none() {
            self.notice =
                Some("This agent does not support branching from this assistant message.".into());
            cx.notify();
            return;
        }
        self.new_main_fork(point, prompt, w, cx);
    }
    pub(super) fn fork_session(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.new_main_fork(None, None, w, cx)
    }
    fn new_main_fork(
        &mut self,
        point: Option<ForkPoint>,
        prompt: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut row) = self.parent_profile(&self.active).filter(|r| r.fork) else {
            self.notice = Some("This agent does not support forking this session.".into());
            cx.notify();
            return;
        };
        row.id = format!("fork-{}", Uuid::new_v4());
        row.kind = "main".into();
        row.point = point;
        let id = row.id.clone();
        self.save_side_row(&row);
        self.side_chats.rows.insert(id.clone(), row);
        self.load_side_history(&id);
        self.save_side_chats();
        self.refresh();
        self.open_session(id, w, cx);
        if let Some(prompt) = prompt {
            self.input.update(cx, |i, cx| i.set_text(prompt, cx));
        }
        cx.notify();
    }
    fn save_side_row(&mut self, row: &SideSession) {
        if let Some(store) = &self.store {
            if let Err(e) = store.upsert_session(&SessionInput {
                id: row.id.clone(),
                agent_id: row.agent.clone(),
                cwd: row.cwd.clone(),
                acp_session_id: (!row.acp.is_empty()).then(|| row.acp.clone()),
                title: Some(row.title.clone()),
                project_id: row.project.clone(),
                additional_directories: Some(row.directories.clone()),
                parent_session_id: row.fork.then(|| row.parent.clone()),
                fork_kind: row.fork.then(|| {
                    if row.point.is_some() {
                        "message"
                    } else {
                        "session"
                    }
                    .into()
                }),
                ..Default::default()
            }) {
                self.notice = Some(format!("Could not save side chat: {e:#}"));
            }
        }
    }
    fn send_side(&mut self, id: &str, queue: bool, cx: &mut Context<Self>) {
        let Some(mut row) = self.side_chats.rows.get(id).cloned() else {
            return;
        };
        if row.kind == "subagent" {
            return;
        }
        let text = self
            .side_chats
            .inputs
            .get(id)
            .map(|i| i.read(cx).text())
            .unwrap_or_default();
        let files = self
            .side_chats
            .attachments
            .get(id)
            .cloned()
            .unwrap_or_default();
        if text.trim().is_empty() && files.is_empty() {
            return;
        }
        let Some(agent) = self
            .agents
            .iter()
            .find(|a| a.id == row.agent && a.installed)
            .cloned()
        else {
            self.notice = Some(
                "The side chat agent is not installed. Install it in Settings → Agents.".into(),
            );
            cx.notify();
            return;
        };
        let mut prompt = vec![json!({"type":"text","text":text})];
        for file in &files {
            match attachment(file) {
                Ok(value) => prompt.push(value),
                Err(e) => {
                    self.notice = Some(format!("Could not attach {}: {e:#}", file.display()));
                    cx.notify();
                    return;
                }
            }
        }
        if row.title == "Side chat" || row.title == "侧边会话" || row.title.is_empty() {
            row.title = crate::composer_logic::chat_label(
                &text,
                &chrono::Local::now().format("%H:%M").to_string(),
            );
        }
        self.save_side_row(&row);
        self.side_chats.rows.insert(id.into(), row.clone());
        let turn = Uuid::new_v4().to_string();
        let chat = self.chats.entry(id.into()).or_default();
        let running = chat.running;
        let cap = backchat_core::interaction::Capabilities {
            llm_boundary: chat.initialized.pointer("/_meta/steering/supported")
                == Some(&json!(true)),
            ..Default::default()
        };
        let intent = if queue {
            backchat_core::interaction::Intent::Queue
        } else if running
            && self.config["default"]["prompt_queue_enabled"] == false
            && cap.llm_boundary
        {
            backchat_core::interaction::Intent::Steer
        } else {
            backchat_core::interaction::Intent::Submit
        };
        let delivery =
            backchat_core::interaction::decide(Some(&row.agent), intent, cap).effective_delivery;
        let steering = running && delivery == backchat_core::interaction::Delivery::LlmBoundary;
        begin_turn(chat, &turn, &text, json!({"attachments":files}));
        if !steering {
            self.persist(id,"user_prompt",json!({"text":text,"turn_id":turn,"attachments":files.iter().map(|p|json!({"path":p,"name":p.file_name().map(|s|s.to_string_lossy())})).collect::<Vec<_>>()}));
        }
        let chat = self.chats.get_mut(id).unwrap();
        if !chat.ready || chat.configuring {
            chat.queued.push((turn.clone(), prompt));
            if !chat.starting && !chat.configuring {
                chat.starting = true;
                let overrides = row
                    .config
                    .iter()
                    .filter_map(|o| {
                        Some((
                            o["id"].as_str()?.to_string(),
                            o.get("currentValue")?.clone(),
                        ))
                    })
                    .collect();
                self.composer_state.overrides.insert(id.into(), overrides);
                let mut options = self.session_options(id, &row.agent);
                self.side_chat_session_options(id, &mut options);
                self.command(Command::StartConfigured {
                    start: StartSession {
                        local_id: id.into(),
                        agent: AgentCommand {
                            program: agent.command,
                            args: agent.args,
                            env: agent.env.into_iter().collect(),
                        },
                        cwd: PathBuf::from(&row.cwd),
                        acp_session_id: (!row.acp.is_empty()).then(|| row.acp.clone()),
                        mcp_servers: self.config["mcp_servers"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default(),
                    },
                    options,
                });
            }
        } else if steering {
            self.command(Command::Steer {
                local_id: id.into(),
                turn_id: turn,
                prompt,
            });
        } else {
            self.command(Command::Prompt {
                local_id: id.into(),
                turn_id: turn,
                prompt,
            });
        }
        self.side_chats.inputs[id].update(cx, |i, cx| i.set_text("", cx));
        self.side_chats.attachments.remove(id);
        self.drafts.remove(id);
        self.save_drafts();
        self.save_side_chats();
        self.refresh();
        cx.notify();
    }
    fn close_side(&mut self, id: &str, cx: &mut Context<Self>) {
        if self
            .side_chats
            .rows
            .get(id)
            .is_some_and(|r| r.kind == "chat")
        {
            self.command(Command::Close {
                local_id: id.into(),
            });
        }
        if let Some(bucket) = self.side_chats.buckets.get_mut(&self.active) {
            bucket.tabs.retain(|v| v != id);
            if bucket.active.as_deref() == Some(id) {
                bucket.active = bucket.tabs.last().cloned();
            }
        }
        self.save_side_chats();
        cx.notify();
    }
    fn promote_side(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self
            .side_chats
            .rows
            .get_mut(id)
            .filter(|r| r.kind == "chat")
        else {
            return;
        };
        row.kind = "main".into();
        let row = row.clone();
        if let Some(bucket) = self.side_chats.buckets.get_mut(&row.parent) {
            bucket.tabs.retain(|t| t != id);
            bucket.active = bucket.tabs.last().cloned();
        }
        self.save_side_row(&row);
        self.save_side_chats();
        self.refresh();
        self.side_chats.visible = false;
        self.open_session(id.into(), w, cx);
    }
    fn side_attach(&mut self, id: String, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach files".into()),
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = weak.update(cx, |s, cx| {
                    s.side_chats
                        .attachments
                        .entry(id)
                        .or_default()
                        .extend(paths);
                    cx.notify();
                });
            }
        })
        .detach();
    }
    pub(super) fn render_side_chats(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.side_chats.visible || self.page != Page::Chat {
            return None;
        }
        let bucket = self.side_chats.buckets.get(&self.active);
        let active = bucket.and_then(|b| b.active.as_ref());
        let expanded = bucket.is_some_and(|b| b.expanded);
        let width = if expanded {
            (self.viewport_width - 240.).max(420.)
        } else {
            420.
        };
        let mut panel = div()
            .id("side-chats")
            .w(px(width))
            .min_w(px(300.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(self.theme.border)
            .bg(self.theme.bg);
        let mut tabs = div()
            .id("side-chat-tabs")
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .flex()
            .gap_1();
        for id in bucket.into_iter().flat_map(|b| &b.tabs) {
            let Some(row) = self.side_chats.rows.get(id) else {
                continue;
            };
            let sid = id.clone();
            let close = id.clone();
            tabs = tabs.child(
                div()
                    .id(SharedString::from(format!("side-tab-{id}")))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .max_w(px(180.))
                    .when(active == Some(id), |d| d.bg(self.theme.panel))
                    .child(
                        self.button(format!("side-select-{id}"), row.title.clone())
                            .max_w(px(135.))
                            .truncate()
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.side_chats
                                    .buckets
                                    .entry(s.active.clone())
                                    .or_default()
                                    .active = Some(sid.clone());
                                s.save_side_chats();
                                cx.notify();
                            })),
                    )
                    .child(
                        self.button(format!("side-close-{id}"), "×")
                            .w(px(18.))
                            .min_w(px(18.))
                            .px_0()
                            .on_click(cx.listener(move |s, _, _, cx| s.close_side(&close, cx))),
                    ),
            );
        }
        panel = panel.child(
            div()
                .h(px(self.layout().shell.chat_header_height))
                .px_2()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_1()
                .child(tabs)
                .child(
                    self.button("side-plus", "+")
                        .on_click(cx.listener(|s, _, _, cx| s.show_side_launcher(cx))),
                )
                .child(
                    self.button("side-expand", if expanded { "↙" } else { "↗" })
                        .on_click(cx.listener(|s, _, _, cx| {
                            let b = s.side_chats.buckets.entry(s.active.clone()).or_default();
                            b.expanded = !b.expanded;
                            cx.notify();
                        })),
                )
                .child(
                    self.button("side-collapse", "")
                        .child(icon("panel-right.svg", 16.))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.side_chats.visible = false;
                            cx.notify();
                        })),
                ),
        );
        let Some(id) = active else {
            let mut launcher = div().p_4().flex().flex_col().gap_3().child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.tr("New tab", "新标签页")),
            );
            let can = self.parent_profile(&self.active).is_some();
            launcher = launcher
                .child(
                    self.row("side-new-chat", self.tr("Side chat", "侧边会话"), false)
                        .when(!can, |d| d.opacity(0.4))
                        .on_click(cx.listener(|s, _, w, cx| s.open_side_chat(w, cx))),
                )
                .child(
                    self.row("side-new-files", self.tr("Files", "文件"), false)
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.side_chats.visible = false;
                            s.right = true;
                            s.load_files(s.cwd.clone());
                            cx.notify();
                        })),
                )
                .child(
                    self.row("side-new-browser", self.tr("Browser", "浏览器"), false)
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.side_chats.visible = false;
                            s.open_browser_url("about:blank", cx);
                        })),
                )
                .child(
                    self.row("side-new-terminal", self.tr("Terminal", "终端"), false)
                        .on_click(cx.listener(|s, _, w, cx| {
                            s.side_chats.visible = false;
                            s.toggle_terminal(w, cx);
                        })),
                );
            return Some(panel.child(launcher).into_any_element());
        };
        let Some(row) = self.side_chats.rows.get(id) else {
            return Some(panel.into_any_element());
        };
        let chat = self.chats.get(id);
        let sid = id.clone();
        panel = panel.child(
            div()
                .px_3()
                .py_2()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(11.))
                .text_color(self.theme.subtle)
                .child(div().flex_1().child(if row.kind == "subagent" {
                    self.tr("Native subagent", "原生子代理")
                } else if row.fork {
                    self.tr("Inherited from main chat", "继承自主会话")
                } else {
                    self.tr("Fresh context", "全新上下文")
                }))
                .when(row.kind == "chat", |d| {
                    d.child(
                        self.button("side-promote", self.tr("Promote to main", "转为主会话"))
                            .on_click(cx.listener(move |s, _, w, cx| s.promote_side(&sid, w, cx))),
                    )
                }),
        );
        let mut history = div()
            .id("side-transcript")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_3()
            .py_3()
            .flex()
            .flex_col()
            .gap_3();
        if let Some(scroll) = self.side_chats.scrolls.get(id) {
            history = history.track_scroll(scroll);
        }
        if let Some(chat) = chat {
            for (i, m) in chat.messages.iter().enumerate() {
                history = history.child(self.message(1_000_000 + i, m, cx));
            }
            if let Some(error) = &chat.error {
                history = history.child(
                    div()
                        .text_size(px(12.))
                        .text_color(self.theme.danger)
                        .child(error.clone()),
                );
            }
            for (request, method, params) in &chat.requests {
                history =
                    history.child(self.request_panel_for(id, request.clone(), method, params, cx));
            }
            if chat.running || chat.starting {
                history = history.child(
                    div()
                        .text_size(px(12.))
                        .text_color(self.theme.subtle)
                        .child(if chat.starting {
                            self.tr("Starting…", "启动中…")
                        } else {
                            self.tr("Working…", "处理中…")
                        }),
                );
            }
        }
        panel = panel.child(history);
        if row.kind == "subagent" {
            return Some(
                panel
                    .child(
                        div()
                            .p_3()
                            .text_size(px(11.))
                            .text_color(self.theme.subtle)
                            .child(self.tr(
                                "This activity is managed by the parent agent.",
                                "此活动由父代理管理。",
                            )),
                    )
                    .into_any_element(),
            );
        }
        let sid = id.clone();
        let attach = id.clone();
        let cancel = id.clone();
        let running = chat.is_some_and(|c| c.running);
        let mut composer = div()
            .m_3()
            .p_3()
            .border_1()
            .border_color(self.theme.border)
            .rounded_xl()
            .bg(self.theme.panel)
            .flex()
            .flex_col()
            .gap_2();
        for (index, path) in self
            .side_chats
            .attachments
            .get(id)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let path = path.clone();
            let remove = id.clone();
            composer = composer.child(
                self.button(
                    format!("side-attachment-{index}"),
                    format!(
                        "{} ×",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    ),
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    if let Some(files) = s.side_chats.attachments.get_mut(&remove) {
                        files.retain(|p| p != &path);
                    }
                    cx.notify();
                })),
            );
        }
        if let Some(input) = self.side_chats.inputs.get(id) {
            composer = composer.child(input.clone());
        }
        composer = composer.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    self.button("side-attach", "")
                        .child(icon("plus.svg", 14.))
                        .on_click(
                            cx.listener(move |s, _, _, cx| s.side_attach(attach.clone(), cx)),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(px(11.))
                        .text_color(self.theme.muted)
                        .truncate()
                        .child(row.agent.clone()),
                )
                .when(running, |d| {
                    d.child(self.button("side-stop", self.tr("Stop", "停止")).on_click(
                        cx.listener(move |s, _, _, cx| {
                            s.command(Command::Cancel {
                                local_id: cancel.clone(),
                            })
                        }),
                    ))
                })
                .child(
                    self.button("side-send", "↑")
                        .bg(self.theme.fg)
                        .text_color(self.theme.bg)
                        .on_click(cx.listener(move |s, _, _, cx| s.send_side(&sid, false, cx))),
                ),
        );
        Some(panel.child(composer).into_any_element())
    }
}
