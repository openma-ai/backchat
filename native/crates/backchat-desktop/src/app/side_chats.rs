//! Original SideChatPanel/newSideDraft/newMainForkDraft and persisted task rail.
use super::*;
mod avatars;
mod compact_composer;
mod native_children;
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
    fork_loaded: HashSet<String>,
    fork_readers: HashMap<String, std::sync::mpsc::Receiver<Result<Vec<backchat_core::storage::PersistedEvent>,String>>>,
    root: PathBuf,
    terminals: HashMap<String, Entity<crate::terminal::TerminalView>>,
    terminal_errors: HashMap<String, String>,
    composer_menu: Option<(String, String)>,
    picker_index: HashMap<String, usize>,
    dismissed: HashMap<String, String>,
    restored: bool,
    last_task: String,
    native_context: HashMap<String, Value>,
    native_projectors: HashMap<String, TurnProjector>,
    seeded_results: HashMap<String, String>,
    recent_key: String,
    recent_cwd: String,
    recent: Vec<Value>,
    artifact_files: Vec<String>,
    recent_receiver: Option<std::sync::mpsc::Receiver<Vec<Value>>>,
}
impl SideChats {
    pub(super) fn scroll_handle(&self, session:&str)->Option<ScrollHandle> {
        self.scrolls.get(session).cloned()
    }
    pub(super) fn stop_terminals(&self, cx: &mut Context<Backchat>) {
        for terminal in self.terminals.values() {
            let _ = terminal.update(cx, |v, cx| v.cancel(cx));
        }
    }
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
            fork_readers: HashMap::new(),
            fork_loaded: HashSet::new(),
            root: root.into(),
            terminals: HashMap::new(),
            terminal_errors: HashMap::new(),
            composer_menu: None,
            picker_index: HashMap::new(),
            dismissed: HashMap::new(),
            restored: false,
            last_task: String::new(),
            native_context: HashMap::new(),
            native_projectors: HashMap::new(),
            seeded_results: HashMap::new(),
            recent_key: String::new(),
            recent_cwd: String::new(),
            recent: vec![],
            artifact_files: vec![],
            recent_receiver: None,
        }
    }
    pub(super) fn apply_theme(&self, t: Theme, cx: &mut Context<Backchat>) {
        for terminal in self.terminals.values() {
            terminal.update(cx, |v, cx| v.set_theme(t, cx));
        }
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
    pub(in crate::app) fn visible_side_annotation_owner(&self) -> Option<String> {
        if !self.side_chats.visible || self.page != Page::Chat {
            return None;
        }
        let id = self.side_chats.buckets.get(&self.active)?.active.as_ref()?;
        self.side_chats
            .rows
            .get(id)
            .filter(|r| matches!(r.kind.as_str(), "chat" | "subagent"))
            .map(|r| r.id.clone())
    }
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
                tabs.retain(|t| {
                    !t["id"].as_str().is_some_and(|id| {
                        self.side_chats
                            .rows
                            .get(id)
                            .is_some_and(|r| &r.parent == parent)
                    }) && t["type"] != "chat"
                        && t["type"] != "subagent"
                });
                for id in &bucket.tabs {
                    if let Some(row) = self.side_chats.rows.get(id) {
                        let mut tab = json!({"id":id,"type":row.kind,"payload":if matches!(row.kind.as_str(),"chat"|"subagent"){json!(id)}else{row.native["payload"].clone()},"label":row.title});
                        if let Some(path) = row.native.get("previewPath") {
                            tab["previewPath"] = path.clone();
                        }
                        for key in ["terminalCwd", "browserTabId", "faviconUrl"] {
                            if let Some(v) = row.native.get(key) {
                                tab[key] = v.clone();
                            }
                        }
                        if row.kind == "terminal" {
                            tab["payload"] = json!("");
                            tab["needsRestore"] = json!(true);
                        }
                        if row.kind == "subagent" {
                            tab["avatarId"] = row.native["avatarId"].clone();
                        }
                        tabs.push(tab);
                    }
                }
                snapshot["tabs"] = json!(tabs);
                snapshot["activeTabId"] = json!(bucket.active);
                snapshot["sideSessions"]=json!(bucket.tabs.iter().filter_map(|id|self.side_chats.rows.get(id)).filter(|r|matches!(r.kind.as_str(),"chat"|"subagent")).map(|r|json!({"row":{"id":r.id,"agent_id":r.agent,"cwd":r.cwd,"acp_session_id":r.acp,"label":r.title,"kind":"side","sideKind":if r.kind=="subagent"{"subagent"}else{"chat"},"status":"ready","sideParent":{"parentSessionId":r.parent,"parentAcpSessionId":r.parent_acp,"inheritance":if r.fork{"fork"}else{"fresh"}},"configOptions":r.config,"availableCommands":r.commands,"subagentAvatarId":r.native["avatarId"]},"turns":self.side_chats.turns.get(&r.id).cloned().unwrap_or_default().into_iter().map(|mut t|{t["sessionId"]=json!(r.id);t}).collect::<Vec<_>>()})).collect::<Vec<_>>());
                snapshot["subagents"]=json!(self.side_chats.rows.values().filter(|r|r.parent==*parent&&r.kind=="subagent").map(|r|json!({"parentSessionId":r.parent,"parentAcpSessionId":r.parent_acp,"childSessionId":r.native["childId"],"viewSessionId":r.id,"avatarId":r.native["avatarId"],"inheritance":if r.native["forkContext"]==true{"fork"}else{"fresh"},"task":r.native["task"],"status":r.native["status"],"startedAt":r.native["startedAt"],"updatedAt":r.native["updatedAt"],"errorMessage":r.native["errorMessage"],"native":r.native})).collect::<Vec<_>>());
                let patch: serde_json::Map<String, Value> = [
                    "version",
                    "tabs",
                    "activeTabId",
                    "activeBrowserTabId",
                    "sideSessions",
                    "subagents",
                ]
                .into_iter()
                .filter_map(|key| snapshot.get(key).cloned().map(|value| (key.into(), value)))
                .collect();
                let _ = store.merge_side_workspace(parent, &Value::Object(patch));
            }
        }
    }
    fn ensure_side_input(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.side_chats.inputs.contains_key(id) {
            return;
        }
        let input = cx.new(|cx| TextInput::new("Ask anything…", true, cx));
        let key = id.to_string();
        cx.subscribe(&input, move |s, _, ev, cx| s.side_input_event(&key, ev, cx))
            .detach();
        let text = self.drafts.get(id).cloned().unwrap_or_default();
        let t = self.theme;
        input.update(cx, |i, cx| {
            i.set_text(text, cx);
            i.foreground = t.fg;
            i.hint = t.subtle;
            i.enter_inserts_newline = self.config["default"]["send_key"] == "mod-enter";
        });
        self.side_chats.inputs.insert(id.into(), input);
        self.side_chats
            .scrolls
            .insert(id.into(), ScrollHandle::new());
    }
    pub(super) fn poll_side_chats(&mut self, cx: &mut Context<Self>) {
        self.poll_fork_history(cx);
        self.poll_side_recommendations(cx);
        let active = self.active.clone();
        if !active.starts_with("draft") {
            self.ensure_fork_history(&active);
        }
        let changed = self.side_chats.last_task != self.active;
        self.side_chats.last_task = self.active.clone();
        if self.side_chats.restored {
            self.sync_inherited_side(&active);
            if let Some(side) = self
                .side_chats
                .buckets
                .get(&active)
                .and_then(|b| b.active.clone())
            {
                self.sync_inherited_side(&side);
            }
            if changed {
                self.restore_selected_side(cx);
            }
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
                for tab in v["tabs"].as_array().into_iter().flatten() {
                    let Some(id) = tab["id"].as_str() else {
                        continue;
                    };
                    let kind = tab["type"].as_str().unwrap_or("");
                    if !matches!(
                        kind,
                        "file" | "artifact" | "browser" | "terminal" | "process"
                    ) {
                        continue;
                    }
                    self.side_chats.rows.entry(id.into()).or_insert_with(||SideSession{id:id.into(),parent:snapshot.task_id.clone(),kind:kind.into(),title:tab["label"].as_str().unwrap_or(kind).into(),native:json!({"payload":tab["payload"],"previewPath":tab["previewPath"],"terminalCwd":tab["terminalCwd"],"browserTabId":tab["browserTabId"]}),..Default::default()});
                    let bucket = self
                        .side_chats
                        .buckets
                        .entry(snapshot.task_id.clone())
                        .or_default();
                    if !bucket.tabs.iter().any(|t| t == id) {
                        bucket.tabs.push(id.into());
                    }
                    if v["activeTabId"] == id {
                        bucket.active = Some(id.into());
                    }
                }
                for side in v["sideSessions"].as_array().into_iter().flatten() {
                    let r = &side["row"];
                    let Some(id) = r["id"].as_str() else { continue };
                    self.side_chats.turns.insert(
                        id.into(),
                        side["turns"].as_array().cloned().unwrap_or_default(),
                    );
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
                        native: v["subagents"]
                            .as_array()
                            .and_then(|a| a.iter().find(|a| a["viewSessionId"] == id))
                            .map(|a| {
                                let mut n = a["native"].clone();
                                if !n.is_object() {
                                    n = json!({});
                                }
                                for key in [
                                    "avatarId",
                                    "task",
                                    "status",
                                    "startedAt",
                                    "updatedAt",
                                    "errorMessage",
                                ] {
                                    if let Some(v) = a.get(key) {
                                        n[key] = v.clone();
                                    }
                                }
                                n["childId"] = a["childSessionId"].clone();
                                n
                            })
                            .unwrap_or_else(|| json!({"avatarId":r["subagentAvatarId"]})),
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
            if self
                .side_chats
                .rows
                .get(&id)
                .is_some_and(|r| matches!(r.kind.as_str(), "chat" | "subagent" | "main"))
            {
                self.ensure_side_input(&id, cx);
            }
        }
        self.restore_selected_side(cx);
    }
    fn restore_selected_side(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self
            .side_chats
            .buckets
            .get(&self.active)
            .and_then(|b| b.active.clone())
        {
            let visible = self.side_chats.visible;
            self.select_side_tool(&id, cx);
            self.side_chats.visible = visible;
        }
    }
    fn load_side_history(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.side_chats.loaded.insert(id.into()) {
            let chat=self.chats.entry(id.into()).or_default();
            if let Some(row)=self.side_chats.rows.get(id) {
                chat.config=row.config.clone();chat.commands=row.commands.clone();chat.session_id=row.acp.clone();
            }
            self.ensure_fork_history(id);
        }
        if let Some(parent)=self.side_chats.rows.get(id).filter(|r|r.fork && r.parent!=id).map(|r|r.parent.clone()) {
            self.ensure_fork_history(&parent);
            self.open_history_window(&parent,cx);
        }
        self.open_history_window(id,cx);
    }
    pub(super) fn side_history_materialized(&mut self,id:&str) {
        if !self.side_chats.rows.contains_key(id) { return; }
        let Some(mut chat)=self.chats.remove(id) else { return; };
        if chat.messages.is_empty() {
            for t in self.side_chats.turns.get(id).cloned().unwrap_or_default() {
                let turn = t["id"].as_str().unwrap_or("");
                begin_turn(
                    &mut chat,
                    turn,
                    t["promptText"].as_str().unwrap_or(""),
                    json!({}),
                );
                let meta = chat.turn_meta.entry(turn.into()).or_default();
                meta.started = t["startedAt"].as_i64().unwrap_or_else(transcript::now);
                meta.status = t["status"].as_str().unwrap_or("unknown").into();
                meta.ended = t["endedAt"].as_i64();
                for e in t["events"].as_array().into_iter().flatten() {
                    project(&mut chat, turn, e.get("payload").unwrap_or(e).clone());
                }
            }
        }
        if let Some(row) = self
            .side_chats
            .rows
            .get(id)
            .filter(|r| r.kind == "subagent")
        {
            let turn = format!("{id}:turn");
            if chat.messages.iter().all(|m| m.kind != "projection") {
                if let Some(text) = row.native["result"].as_str() {
                    project(
                        &mut chat,
                        &turn,
                        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}),
                    );
                }
            }
            chat.running = false;
            chat.ready = true;
            if let Some(meta) = chat.turn_meta.get_mut(&turn) {
                meta.started = row.native["startedAt"]
                    .as_i64()
                    .unwrap_or_else(transcript::now);
                meta.ended = row.native["updatedAt"].as_i64();
                meta.status = if row.native["status"] == "running" {
                    "unknown"
                } else {
                    row.native["status"].as_str().unwrap_or("unknown")
                }
                .into();
            }
        }
        chat.history_loaded = true;
        chat.before_history.clear();
        self.chats.insert(id.into(),chat);
        self.sync_inherited_side(id);
    }
    fn record_side_turn(&mut self, id: &str, kind: &str, value: &Value, at: i64) {
        append_fork_turn(self.side_chats.turns.entry(id.into()).or_default(),kind,value,at);
    }
    pub(super) fn side_chat_event(&mut self, event: &Event, cx: &mut Context<Self>) -> bool {
        let Some(id) = event.local_id().map(str::to_string) else {
            return false;
        };
        match event {
            Event::Request {
                request_id,
                method,
                params,
                ..
            } => {
                if self.route_native_request(&id, request_id, method, params, cx) {
                    return true;
                }
            }
            Event::RequestResolved { request_id, .. } => {
                self.resolve_native_request(&id, request_id)
            }
            Event::SessionReady {
                session_id,
                response,
                ..
            } => {
                if let Some(row) = self.side_chats.rows.get_mut(&id) {
                    row.acp = session_id.clone();
                    row.config = crate::composer_logic::response_options(response);
                    row.commands =
                        crate::composer_logic::normalize_commands(&response["availableCommands"]);
                    self.save_side_chats();
                }
            }
            Event::Response { result, .. } if result["configOptions"].is_array() => {
                if let Some(row) = self.side_chats.rows.get_mut(&id) {
                    row.config = crate::composer_logic::response_options(result);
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
                if let Some(row) = self
                    .side_chats
                    .rows
                    .get_mut(&id)
                    .filter(|r| r.kind == "main" && r.title.is_empty())
                {
                    row.title = crate::composer_logic::chat_label(
                        &text,
                        &chrono::Local::now().format("%H:%M").to_string(),
                    );
                    let row = row.clone();
                    self.save_side_row(&row);
                    self.save_side_chats();
                    self.refresh();
                }
                self.record_side_turn(
                    &id,
                    "user_prompt",
                    &json!({"turn_id":turn_id,"text":text}),
                    chrono::Utc::now().timestamp_millis(),
                );
            }
            Event::BackgroundProcess {
                canonical: Some(canonical),
                ..
            } => {
                self.record_side_turn(
                    &id,
                    "openma_event",
                    canonical,
                    chrono::Utc::now().timestamp_millis(),
                );
            }
            Event::Update { params, .. } => {
                if self.handle_native_update(&id, params, cx) {
                    return true;
                }
                let u = params.get("update").unwrap_or(params);
                self.record_side_turn(
                    &id,
                    u["sessionUpdate"].as_str().unwrap_or("update"),
                    u,
                    chrono::Utc::now().timestamp_millis(),
                );
            }
            Event::TurnComplete {
                result, turn_id, ..
            } => {
                self.settle_native_children(&id, turn_id, cx);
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
        if self.auxiliary_history_follows(&id) {
            if let Some(scroll) = self.side_chats.scrolls.get(&id) { scroll.scroll_to_bottom(); }
        }
        cx.notify();
        false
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
        self.load_side_history(&id, cx);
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
        if self.side_chats.fork_loaded.contains(id) || self.side_chats.fork_readers.contains_key(id) { return; }
        let path=self.root.join("sessions.db");let session=id.to_string();
        let (tx,rx)=std::sync::mpsc::channel();
        self.side_chats.fork_readers.insert(id.into(),rx);
        std::thread::spawn(move || { let _=tx.send(SessionStore::open(path).and_then(|store|store.load_history(&session)).map_err(|e|format!("{e:#}"))); });
    }
    fn poll_fork_history(&mut self,cx:&mut Context<Self>) {
        let completed=self.side_chats.fork_readers.iter().filter_map(|(id,rx)|match rx.try_recv() {
            Ok(value)=>Some((id.clone(),value)),
            Err(std::sync::mpsc::TryRecvError::Disconnected)=>Some((id.clone(),Err("Fork history reader stopped unexpectedly".into()))),
            Err(std::sync::mpsc::TryRecvError::Empty)=>None,
        }).collect::<Vec<_>>();
        for (id,result) in completed {
            self.side_chats.fork_readers.remove(&id);
            match result {
                Ok(rows)=>{
                    self.side_chats.fork_loaded.insert(id.clone());
                    let live=self.side_chats.turns.remove(&id).unwrap_or_default();
                    self.side_chats.turns.insert(id.clone(),vec![]);
                    for row in rows { if let Ok(value)=serde_json::from_str(&row.data) { self.record_side_turn(&id,&row.r#type,&value,row.ts); } }
                    let durable=self.side_chats.turns.entry(id.clone()).or_default();
                    merge_fork_turns(durable,live);
                    if self.history_ui.pages.get(&id).is_some_and(|page|!page.loading) { self.side_history_materialized(&id); }
                }
                Err(error)=>self.notice=Some(format!("Could not load branch history: {error}")),
            }
            cx.notify();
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
        self.composer_state.overrides.insert(id.clone(), overrides);
        self.side_chats.rows.insert(id.clone(), row);
        self.load_side_history(&id, cx);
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
        let mut text = self
            .side_chats
            .inputs
            .get(id)
            .map(|i| i.read(cx).text())
            .unwrap_or_default();
        if let Some(command) = self
            .composer_state
            .skills
            .get(id)
            .or_else(|| self.composer_state.armed.get(id))
        {
            text = format!(
                "/{}{}{}",
                command["name"].as_str().unwrap_or(""),
                if text.trim().is_empty() { "" } else { " " },
                text.trim()
            );
        }
        let files = self
            .side_chats
            .attachments
            .get(id)
            .cloned()
            .unwrap_or_default();
        let annotations = self.prompt_annotations(id);
        if text.trim().is_empty() && files.is_empty() && annotations.is_empty() {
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
        let wire_text = self.annotated_prompt_text(id, &text);
        let mut prompt = if wire_text.trim().is_empty() {
            vec![]
        } else {
            vec![json!({"type":"text","text":wire_text})]
        };
        let mut attachment_metadata = vec![];
        let images = self.chats.get(id).is_some_and(|c| {
            c.initialized
                .pointer("/agentCapabilities/promptCapabilities/image")
                == Some(&json!(true))
        });
        for file in &files {
            match backchat_core::local_files::attachment(file) {
                Ok(Some(value)) => {
                    prompt.push(attachment_block(&value, images));
                    let mut metadata = value;
                    if let Some(object) = metadata.as_object_mut() {
                        object.remove("data");
                    }
                    attachment_metadata.push(metadata);
                }
                Ok(None) => {}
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
        let display_text = crate::composer_logic::prompt_display_text(
            &text,
            &attachment_metadata,
            annotations.len(),
            0,
            false,
        );
        let persisted_text = crate::composer_logic::prompt_display_text(
            &text,
            &attachment_metadata,
            annotations.len(),
            0,
            true,
        );
        let telemetry =
            backchat_core::telemetry::Telemetry::shared(&self.root, env!("CARGO_PKG_VERSION"));
        let _action = telemetry.prompt_action(text.encode_utf16().count(), false);
        telemetry.link_turn(id, &turn, &_action.traceparent());
        begin_turn(
            chat,
            &turn,
            &display_text,
            json!({"prompt_text":text,"attachments":attachment_metadata,"annotations":annotations}),
        );
        chat.queued_wire.insert(turn.clone(), prompt.clone());
        if let Some(runtime) = &self.runtime {
            if let Err(error)=runtime.remember_prompt(id,&turn,json!({"text":persisted_text,"client_id":turn,"turn_id":turn,"annotations":annotations,"attachments":attachment_metadata})){self.notice=Some(format!("Could not prepare prompt metadata: {error}"));cx.notify();return}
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
                self.composer_state
                    .overrides
                    .entry(id.into())
                    .or_insert(overrides);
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
        self.composer_state.skills.remove(id);
        self.composer_state.armed.remove(id);
        self.side_chats.dismissed.remove(id);
        self.side_update_keys(id, cx);
        self.clear_prompt_annotations(id);
        self.drafts.remove(id);
        self.save_drafts();
        self.save_side_chats();
        self.refresh();
        cx.notify();
    }
    fn close_side(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(terminal) = self.side_chats.terminals.remove(id) {
            terminal.update(cx, |v, cx| {
                let _ = v.cancel(cx);
            });
        }
        self.side_chats.terminal_errors.remove(id);
        if let Some(tab) = self
            .side_chats
            .rows
            .get(id)
            .filter(|r| r.kind == "browser")
            .and_then(|r| r.native["browserTabId"].as_str())
            .map(str::to_string)
        {
            self.close_browser_native_tab(&tab, cx);
        }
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
    fn poll_side_recommendations(&mut self, cx: &mut Context<Self>) {
        if !self.side_chats.visible
            || self
                .side_chats
                .buckets
                .get(&self.active)
                .and_then(|b| b.active.as_ref())
                .is_some()
        {
            return;
        }
        let artifacts = self
            .store
            .as_ref()
            .and_then(|s| s.workspace_artifacts(&self.active).ok())
            .unwrap_or(Value::Null);
        self.side_chats.artifact_files = artifacts["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .take(8)
            .map(str::to_owned)
            .collect();
        let cwd = self
            .sessions
            .iter()
            .find(|s| s.id == self.active)
            .map(|s| s.cwd.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| std::env::var("HOME").unwrap_or_default());
        let key = format!("{}:{}", cwd, !self.side_chats.artifact_files.is_empty());
        if self.side_chats.recent_key != key {
            self.side_chats.recent_key = key;
            self.side_chats.recent_cwd = cwd.clone();
            self.side_chats.recent.clear();
            self.side_chats.recent_receiver = None;
            if self.side_chats.artifact_files.is_empty() {
                let (tx, rx) = std::sync::mpsc::channel();
                self.side_chats.recent_receiver = Some(rx);
                std::thread::spawn(move || {
                    let _ = tx.send(backchat_core::local_files::recent(
                        std::path::Path::new(&cwd),
                        Some(8),
                    ));
                });
            }
        }
        if let Some(rows) = self
            .side_chats
            .recent_receiver
            .as_ref()
            .and_then(|r| r.try_recv().ok())
        {
            self.side_chats.recent = rows;
            self.side_chats.recent_receiver = None;
            cx.notify();
        }
    }
    fn render_side_launcher(&self, cx: &Context<Self>) -> Div {
        let can = self.parent_profile(&self.active).is_some();
        let t = self.theme;
        let mut launcher = div()
            .id("side-launcher-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_4()
            .pt_2()
            .pb_6()
            .flex()
            .flex_col()
            .gap_2();
        for (kind, name, hint, asset, shortcut) in [
            (
                "file",
                self.tr("Files", "文件"),
                self.tr("Browse project files", "浏览项目文件"),
                "folder-closed.svg",
                "⌘P",
            ),
            (
                "chat",
                self.tr("Side chat", "侧边会话"),
                self.tr("Fork the current context", "继承当前上下文"),
                "message-circle.svg",
                "",
            ),
            (
                "browser",
                self.tr("Browser", "浏览器"),
                self.tr("Open a website", "打开网站"),
                "globe.svg",
                "⌘T",
            ),
            (
                "terminal",
                self.tr("Terminal", "终端"),
                self.tr("Start an interactive shell", "启动交互式 Shell"),
                "terminal.svg",
                "⌃`",
            ),
        ] {
            if kind == "browser" && self.config["browser"]["enabled"] == false {
                continue;
            }
            let disabled = kind == "chat" && !can;
            launcher = launcher.child(
                div()
                    .id(SharedString::from(format!("side-tile-{kind}")))
                    .w_full()
                    .min_h(px(140.))
                    .flex_shrink_0()
                    .px_4()
                    .py_6()
                    .rounded_xl()
                    .bg(t.panel)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .when(disabled, |d| d.opacity(0.45))
                    .when(!disabled, |d| {
                        d.cursor_pointer().hover(move |d| d.bg(t.surface.selected))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_2()
                            .child(icon(asset, 24.).text_color(t.subtle))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(name),
                            )
                            .child(div().text_size(px(11.)).text_color(t.muted).child(hint)),
                    )
                    .child(
                        div()
                            .h(px(20.))
                            .px_1p5()
                            .rounded_md()
                            .text_size(px(10.))
                            .text_color(t.muted)
                            .child(shortcut),
                    )
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if disabled {
                            return;
                        }
                        match kind {
                            "chat" => s.open_side_chat(w, cx),
                            "file" => {
                                let path = s.side_chats.recent_cwd.clone();
                                s.open_side_tool("file", path, s.tr("Files", "文件"), cx);
                            }
                            "browser" => s.open_browser_url("about:blank", cx),
                            "terminal" => s.open_side_terminal(w, cx),
                            _ => {}
                        }
                    })),
            );
        }
        let artifacts = !self.side_chats.artifact_files.is_empty();
        let rows = if artifacts {
            self.side_chats.artifact_files.iter().map(|path|json!({"path":path,"name":PathBuf::from(path).file_name().unwrap_or_default().to_string_lossy(),"isDir":false})).collect::<Vec<_>>()
        } else {
            self.side_chats.recent.clone()
        };
        if !rows.is_empty() {
            launcher = launcher.child(
                div()
                    .mt_4()
                    .mb_1()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(if artifacts {
                        self.tr("Recently changed files", "最近修改的文件")
                    } else {
                        self.tr("Recommended", "推荐")
                    }),
            );
        }
        for (index, row) in rows.into_iter().enumerate() {
            let path = PathBuf::from(row["path"].as_str().unwrap_or(""));
            let dir = row["isDir"] == true;
            let name = row["name"].as_str().unwrap_or("").to_string();
            let hint = if artifacts {
                path.display().to_string()
            } else {
                self.tr(
                    if dir { "Directory" } else { "File" },
                    if dir { "目录" } else { "文件" },
                )
                .into()
            };
            launcher = launcher.child(
                div()
                    .id(SharedString::from(format!("side-recent-{index}")))
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_2()
                    .py_2()
                    .rounded_lg()
                    .cursor_pointer()
                    .hover(move |d| d.bg(t.panel))
                    .child(
                        div()
                            .size(px(32.))
                            .flex_shrink_0()
                            .rounded_md()
                            .bg(t.panel)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                icon(if dir { "folder-closed.svg" } else { "file.svg" }, 16.)
                                    .text_color(t.subtle),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(name),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(t.subtle)
                                    .child(hint),
                            ),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.open_file(path.clone(), dir);
                        cx.notify();
                    })),
            );
        }
        div().flex_1().min_h_0().flex().flex_col().child(launcher)
    }
    pub(super) fn visible_side_rail_width(&self) -> Option<f32> {
        (self.side_chats.visible && self.page == Page::Chat).then(|| {
            if self.side_chats.buckets.get(&self.active).is_some_and(|b|b.expanded) {
                (self.viewport_width - 240.).max(420.)
            } else {420.}
        })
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
                        self.button(format!("side-select-{id}"), "")
                            .when(row.kind == "subagent", |d| {
                                d.child(avatars::avatar(
                                    row.native["avatarId"].as_str().unwrap_or("1_01"),
                                ))
                            })
                            .when(row.kind == "browser", |d|d.child(self.browser_favicon(row.native["faviconUrl"].as_str(),self.layout().px(14.),active==Some(id))))
                            .child(row.title.clone())
                            .max_w(px(135.))
                            .truncate()
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.select_side_tool(&sid, cx);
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
            return Some(
                panel
                    .child(self.render_side_launcher(cx))
                    .into_any_element(),
            );
        };
        let Some(row) = self.side_chats.rows.get(id) else {
            return Some(panel.into_any_element());
        };
        if row.kind == "file" {
            return Some(
                panel
                    .child(self.render_files_content(cx))
                    .into_any_element(),
            );
        }
        if row.kind == "artifact" {
            return Some(
                panel
                    .child(self.render_artifact_content(
                        std::path::Path::new(row.native["payload"].as_str().unwrap_or("")),
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        if row.kind == "browser" {
            return Some(
                panel
                    .child(self.render_browser_side_content(cx))
                    .into_any_element(),
            );
        }
        if row.kind == "process" {
            return Some(
                panel
                    .child(self.render_background_process(
                        row.native["payload"].as_str().unwrap_or(""),
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        if row.kind == "terminal" {
            if let Some(terminal) = self.side_chats.terminals.get(id) {
                return Some(
                    panel
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .px_3()
                                .pb_3()
                                .child(terminal.clone()),
                        )
                        .into_any_element(),
                );
            }
            return Some(
                panel
                    .child(
                        div().p_3().text_color(self.theme.danger).child(
                            self.side_chats
                                .terminal_errors
                                .get(id)
                                .cloned()
                                .unwrap_or_else(|| "Restoring terminal…".into()),
                        ),
                    )
                    .into_any_element(),
            );
        }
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
        let wheel_id=id.clone();let key_id=id.clone();
        let mut history = div()
            .id("side-transcript")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .on_scroll_wheel(cx.listener(move |s,_:&ScrollWheelEvent,_,cx|s.auxiliary_history_user_scroll(&wheel_id,cx)))
            .on_key_down(cx.listener(move |s,e:&KeyDownEvent,_,cx| {
                if matches!(e.keystroke.key.as_str(),"up"|"down"|"pageup"|"pagedown"|"home"|"end"|"space") { s.auxiliary_history_user_scroll(&key_id,cx); }
            }))
            .px_3()
            .py_3()
            .flex()
            .flex_col()
            .gap_3();
        if let Some(scroll) = self.side_chats.scrolls.get(id) {
            history = history.track_scroll(scroll);
        }
        if let Some(chat) = chat {
            if self.history_ui.pages.get(id).is_some_and(|p|p.initial && p.loading) && chat.messages.is_empty() {
                history=history.child(div().min_h(px(120.)).flex().items_center().justify_center()
                    .child(crate::startup_loader::render(format!("side-history-startup-{id}"),self.theme,true)));
            } else { history = history.child(self.render_transcript_for(id, chat, cx)); }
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
        let mut viewport=div().relative().flex_1().min_h_0().flex().flex_col().child(history);
        if let Some(status)=self.render_history_status_for(id,cx) { viewport=viewport.child(status); }
        if let Some(button)=self.render_auxiliary_scroll_button(id,cx) { viewport=viewport.child(button); }
        panel = panel.child(viewport);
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
        if self
            .side_chats
            .attachments
            .get(id)
            .is_some_and(|rows| !rows.is_empty())
        {
            composer = composer.child(self.render_side_draft_attachments(id, cx));
        }
        if let Some(strip) = self.render_prompt_annotations_for(id, cx) {
            composer = composer.child(strip);
        }
        if let Some(command) = self
            .composer_state
            .skills
            .get(id)
            .or_else(|| self.composer_state.armed.get(id))
        {
            let sid = id.to_owned();
            composer = composer.child(
                self.button(
                    format!("side-command-chip-{id}"),
                    format!("/{} ×", command["name"].as_str().unwrap_or("")),
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.composer_state.skills.remove(&sid);
                    s.composer_state.armed.remove(&sid);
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
                .child(self.render_side_config_controls(id, cx))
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
        Some(
            panel
                .child(self.render_composer_progress_for(id, cx))
                .child(self.render_side_slash(id, cx))
                .child(self.render_side_config_menu(id, cx))
                .child(composer)
                .into_any_element(),
        )
    }
}
impl Backchat {
    pub(super) fn open_side_tool(
        &mut self,
        kind: &str,
        payload: impl Into<Value>,
        label: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> String {
        let payload: Value = payload.into();
        let label: String = label.into();
        let native = if payload.is_object() {
            let mut v = payload.clone();
            v["payload"] = payload.get("url").cloned().unwrap_or(Value::Null);
            v
        } else {
            json!({"payload":payload})
        };
        let id = if kind == "artifact" {
            self.side_chats
                .rows
                .values()
                .find(|r| {
                    r.parent == self.active && r.kind == kind && r.native["payload"] == payload
                })
                .map(|r| r.id.clone())
        } else {
            None
        }
        .unwrap_or_else(|| Uuid::new_v4().to_string());
        let row = SideSession {
            id: id.clone(),
            parent: self.active.clone(),
            kind: kind.into(),
            title: label,
            native,
            ..Default::default()
        };
        self.side_chats.rows.insert(id.clone(), row);
        let bucket = self
            .side_chats
            .buckets
            .entry(self.active.clone())
            .or_default();
        if !bucket.tabs.contains(&id) {
            bucket.tabs.push(id.clone());
        }
        self.select_side_tool(&id, cx);
        id
    }
    pub(super) fn patch_browser_side_metadata(&mut self,browser_id:&str,patch:Value,cx:&mut Context<Self>) {
        let ids=self.side_chats.rows.values().filter(|row|row.kind=="browser"&&row.native["browserTabId"]==browser_id).map(|row|row.id.clone()).collect::<Vec<_>>();
        for id in ids { self.patch_side_tool(&id,patch.clone(),cx); }
    }
    pub(super) fn patch_side_tool(&mut self, id: &str, patch: Value, cx: &mut Context<Self>) {
        if let Some(row) = self.side_chats.rows.get_mut(id) {
            if !row.native.is_object() {
                row.native = json!({});
            }
            for (key, value) in patch.as_object().into_iter().flatten() {
                if key == "label" {
                    if let Some(s) = value.as_str() {
                        row.title = s.into();
                    }
                } else {
                    row.native[key] = value.clone();
                }
            }
        }
        self.save_side_chats();
        cx.notify();
    }
    fn select_side_tool(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(row) = self.side_chats.rows.get(id).cloned() else {
            return;
        };
        self.side_chats
            .buckets
            .entry(self.active.clone())
            .or_default()
            .active = Some(id.into());
        self.side_chats.visible = true;
        self.right = false;
        self.browser_panel.visible = false;
        match row.kind.as_str() {
            "terminal" => self.ensure_side_terminal(id, cx),
            "browser" => {
                if let Some(id) = row.native["browserTabId"].as_str() {
                    self.select_browser_native_tab(id, cx);
                }
            }
            "file" => self.select_file_tab(
                id,
                std::path::Path::new(row.native["payload"].as_str().unwrap_or("")),
                row.native["previewPath"].as_str().map(std::path::Path::new),
            ),
            "artifact" => {
                let path = std::path::Path::new(row.native["payload"].as_str().unwrap_or(""));
                self.select_file_tab(id, path.parent().unwrap_or(path), Some(path));
            }
            "chat"|"subagent"|"main" => { self.ensure_side_input(id,cx);self.load_side_history(id,cx); }
            _ => {}
        }
        self.save_side_chats();
        cx.notify();
    }
}
impl Backchat {
    pub(super) fn inherited_history_parent(&self,id:&str)->Option<String> {
        self.side_chats.rows.get(id).filter(|r|r.fork && r.parent!=id).map(|r|r.parent.clone())
    }
    pub(super) fn visible_side_history_session(&self)->Option<String> {
        if !self.side_chats.visible || self.page!=Page::Chat { return None; }
        self.side_chats.buckets.get(&self.active).and_then(|b|b.active.as_ref())
            .filter(|id|self.side_chats.rows.get(*id).is_some_and(|r|matches!(r.kind.as_str(),"chat"|"subagent"|"main"))).cloned()
    }
    pub(super) fn side_tabs_snapshot(&self) -> Vec<Value> {
        self.side_chats.buckets.get(&self.active).into_iter().flat_map(|b|&b.tabs).filter_map(|id|self.side_chats.rows.get(id)).map(|r|{let mut tab=json!({"id":r.id,"type":r.kind,"label":r.title,"payload":if matches!(r.kind.as_str(),"chat"|"subagent"){json!(r.id)}else{r.native["payload"].clone()}});for key in ["previewPath","browserTabId","avatarId","terminalCwd","faviconUrl"]{if let Some(v)=r.native.get(key){tab[key]=v.clone();}}tab}).collect()
    }
    pub(super) fn activate_side_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        self.select_side_tool(id, cx);
    }
}
impl Backchat {
    pub(crate) fn side_test_snapshot(&self) -> Value {
        json!({"active":self.active,"visible":self.side_chats.visible,"activeTab":self.side_chats.buckets.get(&self.active).and_then(|b|b.active.clone()),"tabs":self.side_tabs_snapshot(),"rows":self.side_chats.rows.values().map(|r|json!({"id":r.id,"parent":r.parent,"kind":r.kind,"title":r.title,"fork":r.fork,"point":r.point,"native":r.native})).collect::<Vec<_>>(),"chats":self.chats.iter().map(|(id,c)|(id.clone(),json!({"running":c.running,"ready":c.ready,"requests":c.requests.len(),"error":c.error,"messages":c.messages.iter().map(|m|json!({"kind":m.kind,"text":m.text,"key":m.key,"detail":m.detail})).collect::<Vec<_>>()}))).collect::<HashMap<_,_>>()})
    }
}

impl Backchat {
    pub(in crate::app) fn ask_response_in_side(
        &mut self,
        annotation: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_side_session(&self.active) || self.is_openma() {
            return;
        }
        self.open_side_chat(w, cx);
        if let Some(id) = self
            .side_chats
            .buckets
            .get(&self.active)
            .and_then(|b| b.active.clone())
            .filter(|id| {
                self.side_chats
                    .rows
                    .get(id)
                    .is_some_and(|r| r.kind == "chat")
            })
        {
            self.add_prompt_annotation(&id, annotation, cx);
            if let Some(input) = self.side_chats.inputs.get(&id) {
                w.focus(&input.read(cx).focus);
            }
        }
    }
}

impl Backchat {
    // session-store.ts turnsFor: own parent turns stay dynamic, with message-fork truncation.
    fn sync_inherited_side(&mut self, id: &str) {
        let Some(row) = self
            .side_chats
            .rows
            .get(id)
            .filter(|r| r.fork && r.parent != id)
            .cloned()
        else {
            return;
        };
        let Some(parent) = self.chats.get(&row.parent) else {
            return;
        };
        let mut messages = parent
            .messages
            .iter()
            .filter(|m| m.detail["inherited"] != true)
            .cloned()
            .collect::<Vec<_>>();
        if let Some(point) = &row.point {
            let points = self
                .side_chats
                .turns
                .get(&row.parent)
                .map(|t| backchat_core::side_sessions::fork_points(t))
                .unwrap_or_default();
            if let Some((turn, _)) = points
                .iter()
                .find(|(_, p)| p.message_id == point.message_id)
            {
                if let Some(index) = messages.iter().rposition(|m| &m.key == turn) {
                    messages.truncate(index + 1);
                }
            }
        }
        let mut metadata = HashMap::new();
        for message in &mut messages {
            let mut meta = parent
                .turn_meta
                .get(&message.key)
                .cloned()
                .unwrap_or_default();
            if meta.status == "running" {
                meta.status = "complete".into();
            }
            message.key = format!("inherited-{id}-{}", message.key);
            message.detail["inherited"] = json!(true);
            metadata.insert(message.key.clone(), meta);
        }
        if let Some(chat) = self.chats.get_mut(id) {
            chat.messages.retain(|m| m.detail["inherited"] != true);
            messages.append(&mut chat.messages);
            chat.messages = messages;
            chat.turn_meta
                .retain(|key, _| !key.starts_with(&format!("inherited-{id}-")));
            chat.turn_meta.extend(metadata);
            chat.projection_indices = chat
                .messages
                .iter()
                .enumerate()
                .filter(|(_, m)| m.kind == "projection")
                .map(|(index, m)| (m.key.clone(), index))
                .collect();
        }
    }
    pub(in crate::app) fn focused_side_composer(&self, w: &Window, cx: &App) -> Option<String> {
        let id = self.visible_side_annotation_owner()?;
        if self
            .side_chats
            .rows
            .get(&id)
            .is_some_and(|r| r.kind == "subagent")
        {
            return None;
        }
        self.side_chats
            .inputs
            .get(&id)
            .filter(|i| i.read(cx).focus.is_focused(w))
            .map(|_| id)
    }
    pub(in crate::app) fn merge_side_attachments(
        &mut self,
        id: &str,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let files = self.side_chats.attachments.entry(id.into()).or_default();
        for path in paths {
            if path.is_file() && !files.contains(&path) {
                files.push(path)
            }
        }
        files.truncate(10);
        cx.notify();
    }
    fn render_side_draft_attachments(&self, id: &str, cx: &Context<Self>) -> Div {
        let mut out = div().flex().flex_wrap().items_center().gap_2().py_2();
        for (index, path) in self
            .side_chats
            .attachments
            .get(id)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let file = json!({"name":name,"path":path,"kind":"file"});
            let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            let preview = if matches!(
                ext.as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" | "bmp"
            ) {
                self.render_attachment(format!("side-draft-{id}-{index}"), file, true, cx)
            } else {
                div()
                    .size(px(44.))
                    .rounded_md()
                    .border_1()
                    .border_color(self.theme.border.opacity(0.5))
                    .bg(self.theme.bg.opacity(0.45))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(2.))
                    .child(icon("file-text.svg", 16.))
                    .child(
                        div()
                            .text_size(px(9.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(if ext.is_empty() {
                                "FILE".into()
                            } else {
                                ext.chars().take(4).collect::<String>().to_uppercase()
                            }),
                    )
                    .into_any_element()
            };
            let owner = id.to_string();
            let path = path.clone();
            out = out.child(
                div()
                    .relative()
                    .group("attachment")
                    .flex_shrink_0()
                    .child(preview)
                    .child(
                        self.button(format!("side-remove-attachment-{id}-{index}"), "×")
                            .absolute()
                            .top(px(2.))
                            .right(px(2.))
                            .size_5()
                            .p_0()
                            .rounded_md()
                            .bg(self.theme.bg.opacity(0.9))
                            .shadow_sm()
                            .opacity(0.)
                            .group_hover("attachment", |d| d.opacity(1.))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if let Some(files) = s.side_chats.attachments.get_mut(&owner) {
                                    files.retain(|p| p != &path)
                                }
                                cx.stop_propagation();
                                cx.notify()
                            })),
                    ),
            );
        }
        out
    }
    pub(in crate::app) fn focus_side_composer(
        &self,
        session: &str,
        w: &mut Window,
        cx: &App,
    ) -> bool {
        if let Some(input) = self.side_chats.inputs.get(session) {
            w.focus(&input.read(cx).focus);
            true
        } else {
            false
        }
    }
}

/// Preserve events received while the durable fork metadata query was in flight.
/// Counts (rather than a set) retain legitimate repeated chunks in one turn.
fn merge_fork_turns(durable: &mut Vec<Value>, live: Vec<Value>) {
    for mut turn in live {
        let Some(saved)=durable.iter_mut().find(|saved|saved["id"]==turn["id"]) else { durable.push(turn);continue; };
        let mut counts=HashMap::<String,usize>::new();
        for event in saved["events"].as_array().into_iter().flatten() { *counts.entry(event.to_string()).or_default()+=1; }
        if let Some(events)=turn["events"].as_array_mut() {
            for event in std::mem::take(events) {
                let count=counts.entry(event.to_string()).or_default();
                if *count>0 { *count-=1; }
                else if let Some(events)=saved["events"].as_array_mut() { events.push(event); }
            }
        }
        if matches!(turn["status"].as_str(),Some("complete"|"cancelled"|"error")) {
            saved["status"]=turn["status"].clone();
            if turn.get("endedAt").is_some() { saved["endedAt"]=turn["endedAt"].clone(); }
        }
    }
}

#[cfg(test)]
mod auxiliary_fork_tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn canonical_history_retains_all_original_fork_point_oracle_cases() {
        let cases:Vec<Value>=serde_json::from_str(include_str!("../../../backchat-core/tests/fixtures/fork-point-oracle.json")).unwrap();
        for (i,case) in cases.iter().enumerate() {
            let mut turns=vec![];
            for turn in case["input"].as_array().unwrap() {
                let id=&turn["id"];let at=turn["startedAt"].as_i64().unwrap_or(0);
                append_fork_turn(&mut turns,"openma_event",&json!({"type":"turn.started","turn_id":id}),at);
                for event in turn["events"].as_array().into_iter().flatten() {
                    append_fork_turn(&mut turns,"openma_event",&json!({"type":"agent.message_chunk","turn_id":id,"raw":{"payload":event.get("payload").unwrap_or(event)}}),at);
                }
                let terminal=match turn["status"].as_str() {Some("complete")=>Some("turn.completed"),Some("cancelled")=>Some("turn.cancelled"),Some("error")=>Some("turn.failed"),_=>None};
                if let Some(kind)=terminal {append_fork_turn(&mut turns,"openma_event",&json!({"type":kind,"turn_id":id}),at);}
            }
            assert_eq!(serde_json::to_value(backchat_core::side_sessions::fork_points(&turns)).unwrap(),case["expected"],"canonical fork oracle {i}");
        }
    }
    #[::core::prelude::v1::test]
    fn asynchronous_fork_metadata_keeps_live_repeated_chunks_and_new_turns() {
        let a=json!({"payload":{"text":"same"}});let b=json!({"payload":{"text":"later"}});
        let mut durable=vec![json!({"id":"one","status":"running","events":[a,a]})];
        merge_fork_turns(&mut durable,vec![json!({"id":"one","status":"complete","events":[a,a,a,b]}),json!({"id":"two","status":"running","events":[]})]);
        assert_eq!(durable[0]["events"],json!([a,a,a,b]));assert_eq!(durable[0]["status"],"complete");assert_eq!(durable[1]["id"],"two");
    }
}

fn append_fork_turn(turns:&mut Vec<Value>,kind:&str,value:&Value,at:i64) {
    if kind=="openma_event" {
        let turn=value["turn_id"].as_str().unwrap_or("");
        match value["type"].as_str().unwrap_or("") {
            "user.message" if value["data"]["input_kind"]!="steering" => {
                append_fork_turn(turns,"user_prompt",&json!({"turn_id":turn,"text":value["data"]["text"]}),at);return;
            }
            "turn.started" => {append_fork_turn(turns,"turn_started",&json!({"turn_id":turn}),at);return;}
            "turn.completed"|"turn.cancelled"|"turn.failed" => {
                if let Some(t)=turns.iter_mut().find(|t|t["id"]==turn) {
                    t["status"]=json!(if value["type"]=="turn.failed" {"error"} else if value["type"]=="turn.cancelled" || value["data"]["stop_reason"]=="cancelled" {"cancelled"} else {"complete"});
                    t["endedAt"]=json!(at);
                }
                return;
            }
            _=>{}
        }
        if let Some(payload)=value.pointer("/raw/payload") {
            let update=payload.get("update").unwrap_or(payload);
            if update["sessionUpdate"].is_string() {
                if let Some(t)=turns.iter_mut().find(|t|t["id"]==turn) {
                    if let Some(events)=t["events"].as_array_mut() {events.push(json!({"payload":update}));}
                }
                return;
            }
        }
    }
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
                turn["status"] = json!(if value.get("result").unwrap_or(value)["stopReason"]
                    == "cancelled"
                {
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
