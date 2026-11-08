mod about;
mod quit;
use about::AboutState;
mod attachment_ui;
use attachment_ui::AttachmentUi;
mod pair_ui;
use pair_ui::PairUi;
mod inline_visualizations;
mod progress_ui;
mod response_selection;
use inline_visualizations::InlineVisualizationsState;
mod workspace_ui;
use progress_ui::ProgressUi;
use workspace_ui::WorkspaceUi;
mod files_ui;
mod tool_ui;
use files_ui::FilesUiState;
mod mentions;
use mentions::Mentions;
mod side_chats;
use side_chats::SideChats;
mod transcript;
use transcript::{TranscriptState, TurnMeta};
mod conversation_timeline;
use conversation_timeline::ConversationTimeline;
mod stream_pacer;
mod stream_ui;
use stream_ui::StreamUi;
mod history_ui;
use history_ui::HistoryUi;
mod sidebar_state;
use sidebar_state::SidebarState;
mod search_ui;
use search_ui::SearchState;
mod project_ui;
use project_ui::ProjectState;
mod activity_ui;
use activity_ui::ActivityState;
mod browser_settings;
mod mcp_apps_ui;
mod sidebar;
use mcp_apps_ui::McpAppsState;
mod mcp_ui;
use mcp_ui::McpSettings;
mod composer_state;
use composer_state::ComposerState;
mod composer_menus;
use composer_menus::ComposerMenus;
mod session_auth;
use session_auth::ComposerAuthUi;
mod openma_ui;
use openma_ui::OpenmaState;
mod appearance;
mod browser_tabs;
mod home;
use crate::layout::LayoutTokens;
use browser_tabs::BrowserPanel;
mod agent_setup;
mod agent_update_control;
mod session_runtime_update;
mod topbar;
mod rename_dialog;
mod archive_dialog;
mod sidebar_menus;
use sidebar_menus::SidebarMenus;
use agent_setup::AgentSetup;
mod requests;
use requests::RequestForm;
mod terminal_panel;
use terminal_panel::TerminalPanel;
mod schedules_ui;
use crate::assets::icon;
use crate::{
    input::{InputEvent, TextInput},
    theme::Theme,
};
use backchat_core::turn::TurnProjector;
use backchat_core::{
    acp::AgentCommand,
    agents::{AgentInfo, discover_agents},
    runtime::{Command, Event, Runtime, SessionOptions, StartSession},
    settings::{SettingsStore, defaults},
    storage::{
        PersistedSession, PersistedWorkspace, ProjectInfo, ProjectInput, SessionInput, SessionStore,
    },
};
use gpui::prelude::*;
use gpui::*;
use schedules_ui::ScheduleState;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::Duration,
};
use uuid::Uuid;

#[derive(Clone, Default)]
struct Message {
    kind: String,
    text: String,
    key: String,
    detail: Value,
}
#[derive(Default)]
struct Chat {
    auth_state: backchat_core::session_auth::SessionAuthState,
    disposed: bool,
    history_loaded: bool,
    before_history: Vec<(String, Value)>,
    canonical_ids: HashSet<String>,
    goal: Value,
    turn_meta: HashMap<String, TurnMeta>,
    messages: Vec<Message>,
    projectors: HashMap<String, TurnProjector>,
    projection_indices: HashMap<String, usize>,
    last_turn: String,
    running: bool,
    starting: bool,
    ready: bool,
    configuring: bool,
    pending_config: Vec<(String, Value)>,
    config: Vec<Value>,
    commands: Vec<Value>,
    queued: Vec<(String, Vec<Value>)>,
    queued_wire: HashMap<String, Vec<Value>>,
    pending_calls: Vec<(String, Value)>,
    requests: Vec<(Value, String, Value)>,
    session_id: String,
    error: Option<String>,
    usage: Value,
    initialized: Value,
    queued_ids: Vec<String>,
}
#[derive(Clone, PartialEq)]
enum Page {
    Chat,
    Settings(String),
    Projects,
    Scheduled,
}
#[derive(Clone)]
enum Popup {
    RuntimeLocations,
    ThemeSelect(bool),
    SidePanel,
    Run,
    Agents,
    Config(String),
    Projects,
    Search,
    Session(String),
    Topbar(String),
    Rename(String),
    ConfirmDelete(String),
    Permissions,
    AddAgent,
    Mcp,
    Raw(Value),
}
pub struct Backchat {
    accessibility: crate::accessibility::Accessibility,
    quit_requested: bool,
    about: AboutState,
    attachment_ui: AttachmentUi,
    pair_ui: PairUi,
    inline_visualizations: InlineVisualizationsState,
    workspace_ui: WorkspaceUi,
    progress_ui: ProgressUi,
    files_ui: FilesUiState,
    mentions: Mentions,
    side_chats: SideChats,
    transcript_ui: TranscriptState,
    history_ui: HistoryUi,
    stream_ui: StreamUi,
    conversation_timeline: ConversationTimeline,
    sidebar_state: SidebarState,
    search_ui: SearchState,
    projects_ui: ProjectState,
    activity: ActivityState,
    mcp_settings: McpSettings,
    mcp_apps: McpAppsState,
    composer_state: ComposerState,
    composer_menus: ComposerMenus,
    composer_auth_ui: ComposerAuthUi,
    openma: OpenmaState,
    browser_panel: BrowserPanel,
    viewport_width: f32,
    viewport_height: f32,
    agent_setup: AgentSetup,
    agent_updates: agent_update_control::AgentUpdateControl,
    runtime_updates: session_runtime_update::RuntimeUpdates,
    topbar: topbar::TopbarState,
    rename_dialog: rename_dialog::RenameState,
    archive_dialog: archive_dialog::ArchiveState,
    sidebar_menus: SidebarMenus,
    nav_history: Vec<(Page, String)>,
    nav_index: usize,
    permission_policy: Option<backchat_core::runtime::PermissionPolicy>,
    request_forms: HashMap<String, RequestForm>,
    terminal_panel: TerminalPanel,
    scheduler: ScheduleState,
    root: PathBuf,
    settings: Option<SettingsStore>,
    config: Value,
    store: Option<SessionStore>,
    runtime: Option<Runtime>,
    agents: Vec<AgentInfo>,
    sessions: Vec<PersistedSession>,
    projects: Vec<ProjectInfo>,
    workspaces: Vec<PersistedWorkspace>,
    chats: HashMap<String, Chat>,
    drafts: HashMap<String, String>,
    active: String,
    selected_agent: String,
    cwd: PathBuf,
    project: Option<String>,
    page: Page,
    previous_page: Page,
    popup: Option<Popup>,
    menu_anchor: Option<Point<Pixels>>,
    input: Entity<TextInput>,
    search: Entity<TextInput>,
    form: Entity<TextInput>,
    theme: Theme,
    system_dark: bool,
    notice: Option<String>,
    sidebar: bool,
    right: bool,
    expanded: HashSet<String>,
    scroll: ScrollHandle,
    follow: bool,
    attachments: Vec<PathBuf>,
    zoom: f32,
    focus: FocusHandle,
    suggestion: Option<String>,
    template: Option<Value>,
}
impl Backchat {
    pub fn new(root: PathBuf, w: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::frame_observation::install(&root,w);
        let mut errors = vec![];
        let settings = SettingsStore::open(&root)
            .map_err(|e| errors.push(format!("Settings: {e:#}")))
            .ok();
        let config = settings
            .as_ref()
            .map(|s| s.snapshot())
            .unwrap_or_else(defaults);
        let store = SessionStore::open(root.join("sessions.db"))
            .map_err(|e| errors.push(format!("Storage: {e:#}")))
            .ok();
        let sessions = store
            .as_ref()
            .and_then(|s| s.list_sessions_for_sidebar().ok())
            .unwrap_or_default();
        let projects = store
            .as_ref()
            .and_then(|s| s.list_projects().ok())
            .unwrap_or_default();
        let workspaces = store
            .as_ref()
            .and_then(|s| s.list_workspaces(None).ok())
            .unwrap_or_default();
        let runtime = Runtime::shared(&root)
            .map_err(|e| errors.push(format!("Agent runtime: {e:#}")))
            .ok();
        let pair_ui = PairUi::new(&root, store.as_ref(), runtime.as_ref());
        let agents = discover_agents(&root, &config);
        let selected_agent = agents
            .iter()
            .find(|a| a.enabled && a.installed)
            .map(|a| a.id.clone())
            .unwrap_or_default();
        let cwd = config["default"]["workspace_path"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("workspaces"));
        let _ = std::fs::create_dir_all(&cwd);
        let system_dark = matches!(
            w.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let theme = Theme::from_settings(&config, system_dark);
        let input = cx.new(|cx| TextInput::new("Ask anything…", true, cx));
        let search = cx.new(|cx| TextInput::new("Search chats and messages…", false, cx));
        let form = cx.new(|cx| TextInput::new("", true, cx));
        cx.subscribe_in(&input, w, |s, _, ev, w, cx| match ev {
            InputEvent::Submit { queue } => s.send(*queue, w, cx),
            InputEvent::Changed(t) => {
                s.drafts.insert(s.active.clone(), t.clone());
                s.save_drafts();
                s.composer_state.picker_index = 0;
                s.update_composer_keys(cx);
                cx.notify();
            }
            InputEvent::Escape => s.composer_escape(cx),
            InputEvent::Navigate(delta) => s.composer_navigate(*delta, cx),
            InputEvent::NavigateEdge(_) => {},
            InputEvent::Complete => s.complete_composer(w, cx),
            InputEvent::EmptyBackspace => s.composer_empty_backspace(cx),
        })
        .detach();
        cx.subscribe_in(&search, w, |s, _, event, w, cx| {
            s.search_input(event, w, cx)
        })
        .detach();
        cx.subscribe_in(&form, w, |s, _, ev, w, cx| {
            if matches!(ev, InputEvent::Changed(_)) { cx.notify(); }
            if matches!(ev,InputEvent::Escape) && matches!(s.popup,Some(Popup::Rename(_))) { s.close_rename(w,cx); }
            if let InputEvent::Submit { .. } = ev {
                if !matches!(s.popup, Some(Popup::AddAgent | Popup::Mcp)) {
                    s.submit_form(w, cx)
                }
            }
        })
        .detach();
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                if weak.update(cx, |s, cx| s.poll(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                if weak.update(cx, |s, cx| { s.poll_stream_text(cx); s.poll_conversation_timeline(cx); }).is_err() { break; }
            }
        }).detach();
        let drafts = std::fs::read(root.join("backchat-native-drafts.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let scheduler = ScheduleState::new(&root, cx);
        let terminal_panel = TerminalPanel::new(&root);
        let agent_setup = AgentSetup::new(cx);
        let agent_updates = agent_update_control::AgentUpdateControl::new(cx);
        let openma = OpenmaState::new(
            &root,
            runtime.as_ref().map(|r| r.sender()),
            &projects,
            &config,
            cx,
        );
        let projects_ui = ProjectState::new(
            &root,
            runtime.as_ref().map(|r| r.sender()),
            openma.account.clone(),
            cx,
        );
        let mcp_settings = McpSettings::new(cx);
        let activity = ActivityState::new(&root);
        let inline_visualizations = InlineVisualizationsState::new(&root);
        let workspace_ui = WorkspaceUi::new(&root, cx);
        let progress_ui = ProgressUi::new(cx);
        let files_ui = FilesUiState::new(&root, cx);
        let mentions = Mentions::new();
        let side_chats = SideChats::new(&root, cx);
        let transcript_ui = TranscriptState::new(cx);
        cx.subscribe_in(&transcript_ui.editor, w, |s, _, event, w, cx| match event {
            InputEvent::Submit { .. } => s.submit_prompt_edit(w, cx),
            InputEvent::Escape => {
                s.transcript_ui.editing = None;
                cx.notify()
            }
            _ => {}
        })
        .detach();
        let sidebar_state = SidebarState::new(&root, cx);
        let composer_state = ComposerState::new(&root);
        let composer_menus = ComposerMenus::new(w, cx);
        let search_ui = SearchState::new(&root);
        let browser_panel = BrowserPanel::new(&root);
        let mcp_apps = McpAppsState::new(&root, &config);
        let mut result = Self {
            accessibility: crate::accessibility::Accessibility::new(w, cx),
            quit_requested: false,
            about: AboutState::new(),
            attachment_ui: AttachmentUi::default(),
            pair_ui,
            inline_visualizations,
            workspace_ui,
            progress_ui,
            files_ui,
            mentions,
            side_chats,
            transcript_ui,
            history_ui: HistoryUi::default(),
            stream_ui: StreamUi::default(),
            conversation_timeline: ConversationTimeline::default(),
            sidebar_state,
            search_ui,
            projects_ui,
            activity,
            mcp_settings,
            mcp_apps,
            composer_state,
            composer_menus,
            composer_auth_ui: ComposerAuthUi::default(),
            openma,
            browser_panel,
            viewport_width: f32::from(w.viewport_size().width),
            viewport_height: f32::from(w.viewport_size().height),
            agent_setup,
            agent_updates,
            runtime_updates: Default::default(),
            topbar: topbar::TopbarState::new(cx),
            rename_dialog: rename_dialog::RenameState::new(cx),
            archive_dialog: archive_dialog::ArchiveState::new(cx),
            sidebar_menus: SidebarMenus::new(&root,cx),
            nav_history: vec![(Page::Chat, "draft".into())],
            nav_index: 0,
            permission_policy: None,
            request_forms: HashMap::new(),
            terminal_panel,
            scheduler,
            root: root.clone(),
            settings,
            config,
            store,
            runtime,
            agents,
            sessions,
            projects,
            workspaces,
            chats: HashMap::new(),
            drafts,
            active: "draft".into(),
            selected_agent,
            cwd,
            project: None,
            page: Page::Chat,
            previous_page: Page::Chat,
            popup: None,
            menu_anchor: None,
            input,
            search,
            form,
            theme,
            system_dark,
            notice: (!errors.is_empty()).then(|| errors.join("\n")),
            sidebar: true,
            right: false,
            expanded: std::fs::read(root.join("backchat-sidebar-disclosures.json"))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default(),
            scroll: ScrollHandle::new(),
            follow: true,
            attachments: vec![],
            zoom: 1.,
            focus: cx.focus_handle(),
            suggestion: None,
            template: None,
        };
        let text = result.drafts.get("draft").cloned().unwrap_or_default();
        result.input.update(cx, |i, cx| i.set_text(text, cx));
        result.load_agent_cache();
        if let Some(recent) = result.composer_state.recent["agentId"]
            .as_str()
            .filter(|id| {
                result
                    .agents
                    .iter()
                    .any(|a| a.id == *id && a.installed && a.enabled)
            })
        {
            result.selected_agent = recent.into();
        }
        result.install_progress_handlers(w, cx);
        result.apply_theme(cx);
        if !result.selected_agent.is_empty() {
            result.inspect_agent(result.selected_agent.clone(), cx);
        }
        w.focus(&result.input.read(cx).focus);
        result
    }
    pub(crate) fn rename_test_snapshot(&self,cx:&App)->Value {
        json!({"open":matches!(self.popup,Some(Popup::Rename(_))),"input":self.form.read(cx).geometry_for_testing()})
    }
    pub(crate) fn chat_test_snapshot(&self, cx: &App) -> Value {
        let chat = self.chats.get(&self.active);
        json!({"active":self.active,"input":self.input.read(cx).text(),"goal":chat.map(|c|&c.goal),"running":chat.map(|c|c.running),"queued":chat.map(|c|&c.queued_ids),"turns":chat.map(|c|c.messages.iter().filter(|m|m.kind=="user").map(|m|json!({"id":m.key,"text":m.text,"detail":m.detail,"projection":c.messages.iter().find(|p|p.kind=="projection"&&p.key==m.key).map(|p|&p.detail),"status":c.turn_meta.get(&m.key).map(|t|&t.status),"error":c.turn_meta.get(&m.key).and_then(|t|t.error.as_ref())})).collect::<Vec<_>>())})
    }
    fn layout(&self) -> LayoutTokens {
        let mut l = LayoutTokens::new(self.theme, self.zoom);
        if let Some(width) = self.sidebar_state.width {
            l.shell.sidebar_width = width * self.zoom;
            l.shell.sidebar_footprint = l.shell.sidebar_width + l.shell.stage_inset;
        }
        l
    }
    fn zh(&self) -> bool {
        crate::i18n::is_chinese(self.config["appearance"]["language"].as_str().unwrap_or("system"))
    }
    fn tr<'a>(&self, en: &'a str, zh: &'a str) -> &'a str {
        if self.zh() { zh } else { en }
    }
    fn apply_theme(&mut self, cx: &mut Context<Self>) {
        let theme = Theme::from_settings(&self.config, self.system_dark);
        if theme.id() != self.theme.id() {
            self.sidebar_state.width = None;
        }
        self.theme = theme;
        let t = self.theme;
        // Original Appearance persists font_size/density without applying a
        // renderer-wide scale; input typography follows the shared CSS tokens.
        let font = self.layout().type_scale.body;
        self.composer_menus.apply_theme(t, cx);
        let placeholder = home::theme_text(
            &t.definition()["presentation"]["homeComposer"]["placeholder"],
            if self.zh() { "zh-CN" } else { "en" },
        )
        .unwrap_or(self.tr("Ask anything…", "有什么想聊的？"))
        .to_string();
        for i in [&self.input, &self.search, &self.form] {
            i.update(cx, |i, cx| {
                i.foreground = t.fg;
                i.hint = t.subtle;
                i.font_size = font;
                cx.notify()
            });
        }
        self.input
            .update(cx, |i, _| i.placeholder = placeholder.into());
        let l = self.layout();
        if matches!(self.popup,Some(Popup::Rename(_))) {
            self.form.update(cx,|i,cx|{i.min_height=l.dialog.input_height;i.max_height=l.dialog.input_height;i.padding_inline=l.dialog.input_padding;i.line_height=l.type_scale.ui_leading;cx.notify();});
        }
        self.input.update(cx, |i, cx| {
            i.min_height = l.composer.body_min_height;
            i.line_height = l.type_scale.prose_leading;
            i.max_height = l.px(220.);
            i.font_size = l.type_scale.body;
            cx.notify();
        });
        let chinese=self.zh();
        let settings_search_placeholder=self.translated("settings.search");
        self.sidebar_state.settings_search.update(cx, |i, cx| {
            i.foreground = t.fg;
            i.hint = t.subtle;
            i.placeholder = settings_search_placeholder.into();
            i.min_height = l.px(36.);
            i.center_single_line = true;
            i.font_size = l.type_scale.ui;
            i.line_height = l.type_scale.ui_leading;
            cx.notify();
        });
        self.sidebar_state.name.update(cx, |i, cx| {
            i.foreground = t.fg;
            i.hint = t.subtle;
            cx.notify()
        });
        self.transcript_ui.editor.update(cx, |i, cx| {
            i.foreground = t.fg;
            i.hint = t.subtle;
            cx.notify()
        });
        self.workspace_ui.apply_theme(t, cx);
        self.progress_ui.apply_theme(t, cx);
        self.side_chats.apply_theme(t, cx);
        self.projects_ui.apply_theme(t, cx);
        self.mcp_settings.apply_theme(t, cx);
        self.openma.apply_theme(t, cx);
        self.browser_panel.apply_theme(t, cx);
        self.scheduler.apply_theme(t, cx);
        self.terminal_panel.apply_theme(t, cx);
        self.agent_setup.apply_theme(t, cx);
        cx.notify();
    }
    fn patch(&mut self, patch: Value, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.settings {
            match s.patch(patch) {
                Ok(v) => {
                    self.config = v;
                    self.agents = discover_agents(&self.root, &self.config);
                    self.apply_theme(cx)
                }
                Err(e) => self.notice = Some(format!("Could not save settings: {e:#}")),
            }
        }
        cx.notify();
    }
    fn setting(&mut self, section: &str, key: &str, value: Value, cx: &mut Context<Self>) {
        let mut v = self.config[section].clone();
        v[key] = value;
        self.patch(json!({section:v}), cx)
    }
    fn save_drafts(&self) {
        if let Ok(b) = serde_json::to_vec(&self.drafts) {
            let path = self.root.join("backchat-native-drafts.json");
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, b).is_ok() {
                let _ = std::fs::rename(tmp, path);
            }
        }
    }
    fn refresh(&mut self) {
        if let Some(s) = &self.store {
            match s.list_sessions_for_sidebar() {
                Ok(v) => self.sessions = v.into_iter().filter(|row| !self.archive_hidden(&row.id)).collect(),
                Err(e) => self.notice = Some(e.to_string()),
            }
            self.projects = s.list_projects().unwrap_or_default();
            self.workspaces = s.list_workspaces(None).unwrap_or_default();
        }
    }
    fn session_options(&self, id: &str, agent: &str) -> SessionOptions {
        let row = self.sessions.iter().find(|r| r.id == id);
        let mut options = SessionOptions {
            agent_id: Some(agent.into()),
            additional_directories: row
                .and_then(|r| r.additional_directories.clone())
                .unwrap_or_default()
                .into_iter()
                .map(PathBuf::from)
                .collect(),
            permission_policy: row
                .and_then(|r| r.permission_policy.as_ref())
                .and_then(|p| serde_json::from_value(json!(p)).ok())
                .or(self.permission_policy),
            ..Default::default()
        };
        self.side_chat_session_options(id, &mut options);
        options
    }
    fn command(&mut self, c: Command) {
        let telemetry =
            backchat_core::telemetry::Telemetry::shared(&self.root, env!("CARGO_PKG_VERSION"));
        let mut action = if let Command::Cancel { local_id } = &c {
            Some(
                telemetry.cancel_action(
                    local_id,
                    self.chats
                        .get(local_id)
                        .filter(|chat| chat.running)
                        .map(|chat| chat.last_turn.as_str()),
                ),
            )
        } else {
            None
        };
        if let Some(r) = &self.runtime {
            if let Err(e) = r.send(c) {
                if let Some(a) = &mut action {
                    a.failed("Error");
                }
                self.notice = Some(format!("Agent command failed: {e:#}"));
            }
        } else {
            if let Some(a) = &mut action {
                a.failed("Error");
            }
            self.notice = Some(
                "Agent runtime is unavailable. Restart after correcting the startup error.".into(),
            );
        }
    }
    fn new_chat(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.history_leave();
        self.detach_openma();
        self.active = format!("draft-{}", Uuid::new_v4());
        self.page = Page::Chat;
        self.project = None;
        self.suggestion = None;
        self.template = None;
        self.popup = None;
        self.attachments.clear();
        self.ensure_terminal(cx);
        self.input.update(cx, |i, cx| i.set_text("", cx));
        w.focus(&self.input.read(cx).focus);
        cx.notify();
    }
    fn open_session(&mut self, id: String, w: &mut Window, cx: &mut Context<Self>) {
        if self.pair_ui.groups.iter().any(|p| p.pair.id == id) {
            self.open_pair(id, w, cx);
            return;
        }
        self.history_enter(&id);
        self.remember_session(&id);
        self.detach_openma();
        self.active = id.clone();
        self.page = Page::Chat;
        self.popup = None;
        self.attachments.clear();
        if let Some(s) = self.sessions.iter().find(|s| s.id == id) {
            self.cwd = PathBuf::from(&s.cwd);
            self.selected_agent = s.agent_id.clone();
            self.project = s.project_id.clone();
        }
        self.open_history_window(&id, cx);
        self.input.update(cx, |i, cx| {
            i.set_text(
                self.drafts.get(&self.active).cloned().unwrap_or_default(),
                cx,
            )
        });
        self.command(Command::Snapshot {
            local_id: self.active.clone(),
        });
        self.ensure_terminal(cx);
        self.update_composer_keys(cx);
        w.focus(&self.input.read(cx).focus);
        cx.notify();
    }
    fn hydrate_session_history(&mut self, id: &str) -> anyhow::Result<()> {
        if self.chats.get(id).is_some_and(|chat| chat.history_loaded) {
            return Ok(());
        }
        if self.history_ui.pages.get(id).is_some_and(|page| page.loading && page.initial) {
            return Ok(());
        }
        let Some(store) = &self.store else {
            return Ok(());
        };
        let events = store.load_history_page(id, &backchat_core::storage::HistoryPageOptions {
            limit: Some(1600), before_seq: None,
        })?;
        hydrate_history(self.chats.entry(id.into()).or_default(), &events);
        let page = self.history_ui.pages.entry(id.into()).or_default();
        page.has_more = events.len() >= 1600;
        page.rows = events;
        self.inspect_history_runtime(id);
        Ok(())
    }
    fn persist(&mut self, id: &str, kind: &str, data: Value) {
        if let Some(s) = &self.store {
            if let Err(e) = s.append_event(id, kind, &data) {
                self.notice = Some(format!("Could not save conversation: {e:#}"))
            }
        }
    }
    fn send(&mut self, queue: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.is_pair() {
            self.send_pair(cx);
            return;
        }
        if self.submit_project(w, cx) {
            return;
        }
        if self.is_openma() {
            self.send_openma(cx);
            return;
        }
        if self.composer_auth_blocks_send() {
            return;
        }
        if self.intercept_composer_submit(w, cx) {
            return;
        }
        let mut text = self.composer_submit_text(cx);
        if let Some(t) = &self.template {
            if !text.trim().is_empty() {
                text = format!(
                    "{}{}{}",
                    t["before"].as_str().unwrap_or(""),
                    text.trim(),
                    t["after"].as_str().unwrap_or("")
                );
            }
        }
        let references = self
            .mentions
            .references
            .get(&self.active)
            .cloned()
            .unwrap_or_default();
        let annotations = self.prompt_annotations(&self.active);
        let annotated_text =
            self.annotated_prompt_text(&self.active, &mentions::prompt_context(&text, &references));
        if text.trim().is_empty()
            && self.attachments.is_empty()
            && references.is_empty()
            && annotations.is_empty()
        {
            return;
        }
        let Some(agent) = self
            .agents
            .iter()
            .find(|a| a.id == self.selected_agent && a.installed)
            .cloned()
        else {
            self.popup = Some(Popup::Agents);
            self.notice = Some("Choose an installed agent before sending.".into());
            cx.notify();
            return;
        };
        let telemetry =
            backchat_core::telemetry::Telemetry::shared(&self.root, env!("CARGO_PKG_VERSION"));
        let mut action = telemetry.prompt_action(text.encode_utf16().count(), false);
        self.remember_composer_run();
        if self.active.starts_with("draft") {
            let old = self.active.clone();
            let id = Uuid::new_v4().to_string();
            let mut row = SessionInput {
                id: id.clone(),
                agent_id: agent.id.clone(),
                cwd: self.cwd.display().to_string(),
                title: Some(crate::composer_logic::chat_label(
                    &text,
                    &chrono::Local::now().format("%H:%M").to_string(),
                )),
                project_id: self.project.clone(),
                ..Default::default()
            };
            if let Err(e) = self.apply_draft_workspace(&old, &mut row) {
                self.notice = Some(format!("Could not select workspace: {e:#}"));
                cx.notify();
                return;
            }
            if let Some(s) = &self.store {
                if let Err(e) = s.upsert_session(&row) {
                    self.notice = Some(format!("Could not create session: {e:#}"));
                    cx.notify();
                    return;
                }
            }
            self.active = id;
            self.drafts.remove(&old);
            if let Some(references) = self.mentions.references.remove(&old) {
                self.mentions
                    .references
                    .insert(self.active.clone(), references);
            }
            if let Some(overrides) = self.composer_state.overrides.remove(&old) {
                self.composer_state
                    .overrides
                    .insert(self.active.clone(), overrides);
            }
            self.refresh();
        }
        let running = self.chats.get(&self.active).is_some_and(|c| c.running);
        let capabilities = backchat_core::interaction::Capabilities {
            llm_boundary: self.chats.get(&self.active).is_some_and(|c| {
                c.initialized.pointer("/_meta/steering/supported") == Some(&Value::Bool(true))
            }),
            interrupt: false,
            collect: false,
        };
        let intent = if queue {
            backchat_core::interaction::Intent::Queue
        } else if running
            && self.config["default"]["prompt_queue_enabled"] == false
            && capabilities.llm_boundary
        {
            backchat_core::interaction::Intent::Steer
        } else {
            backchat_core::interaction::Intent::Submit
        };
        let mut delivery =
            backchat_core::interaction::decide(Some(&agent.id), intent, capabilities)
                .effective_delivery;
        if running && !queue && delivery == backchat_core::interaction::Delivery::Unsupported {
            delivery = backchat_core::interaction::Delivery::TurnEnd;
        }
        let steering = running && delivery == backchat_core::interaction::Delivery::LlmBoundary;
        let id = self.active.clone();
        let turn_id = Uuid::new_v4().to_string();
        telemetry.link_turn(&id, &turn_id, &action.traceparent());
        let wire_text = annotated_text;
        let mut prompt = if wire_text.trim().is_empty() {
            vec![]
        } else {
            vec![json!({"type":"text","text":wire_text})]
        };
        let mut attachment_metadata = vec![];
        let image_capability = self.chats.get(&id).is_some_and(|c| {
            c.initialized
                .pointer("/agentCapabilities/promptCapabilities/image")
                == Some(&json!(true))
        });
        for path in &self.attachments {
            match backchat_core::local_files::attachment(path) {
                Ok(Some(v)) => {
                    prompt.push(attachment_block(&v, image_capability));
                    let mut metadata = v;
                    if let Some(object) = metadata.as_object_mut() {
                        object.remove("data");
                    }
                    attachment_metadata.push(metadata);
                }
                Ok(None) => {}
                Err(e) => {
                    self.notice = Some(format!("Could not attach {}: {e}", path.display()));
                    cx.notify();
                    return;
                }
            }
        }
        let display_text = crate::composer_logic::prompt_display_text(
            &text,
            &attachment_metadata,
            annotations.len(),
            references.len(),
            false,
        );
        let persisted_text = crate::composer_logic::prompt_display_text(
            &text,
            &attachment_metadata,
            annotations.len(),
            references.len(),
            true,
        );
        begin_turn(
            self.chats.entry(id.clone()).or_default(),
            &turn_id,
            &display_text,
            json!({"prompt_text":text,"attachments":attachment_metadata,"session_references":references,"annotations":annotations}),
        );
        if let Some(runtime) = &self.runtime {
            if let Err(error)=runtime.remember_prompt(&id,&turn_id,json!({"text":persisted_text,"client_id":turn_id,"turn_id":turn_id,"attachments":attachment_metadata,"session_references":references,"annotations":annotations})){action.failed("Error");self.notice=Some(format!("Could not prepare prompt metadata: {error}"));cx.notify();return}
        }
        let chat = self.chats.get_mut(&id).unwrap();
        chat.queued_wire.insert(turn_id.clone(), prompt.clone());
        if !chat.ready || chat.configuring {
            chat.queued.push((turn_id.clone(), prompt));
            if !chat.starting && !chat.configuring {
                chat.starting = true;
                let native = self
                    .sessions
                    .iter()
                    .find(|s| s.id == id)
                    .map(|s| s.acp_session_id.clone())
                    .filter(|s| !s.is_empty());
                let mcp = self.config["mcp_servers"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                let options = self.session_options(&id, &agent.id);
                self.command(Command::StartConfigured {
                    start: StartSession {
                        local_id: id.clone(),
                        agent: AgentCommand {
                            program: agent.command,
                            args: agent.args,
                            env: agent.env.into_iter().collect(),
                        },
                        cwd: self.cwd.clone(),
                        acp_session_id: native,
                        mcp_servers: mcp,
                    },
                    options,
                });
            }
        } else if steering {
            self.command(Command::Steer {
                local_id: id.clone(),
                turn_id,
                prompt,
            });
        } else {
            self.command(Command::Prompt {
                local_id: id.clone(),
                turn_id,
                prompt,
            });
        }
        self.clear_prompt_annotations(&id);
        self.mentions.references.remove(&id);
        self.drafts.remove(&id);
        self.save_drafts();
        self.input.update(cx, |i, cx| i.set_text("", cx));
        self.attachments.clear();
        self.template = None;
        self.suggestion = None;
        self.composer_state.skills.remove(&self.active);
        self.composer_state.armed.remove(&self.active);
        self.composer_state.dismissed = None;
        self.update_composer_keys(cx);
        self.follow = true;
        cx.notify();
    }
    fn poll(&mut self, cx: &mut Context<Self>) {
        self.poll_history(cx);
        self.poll_response_selection(cx);
        self.poll_about(cx);
        if let Some(settings) = &mut self.settings {
            match settings.refresh() {
                Ok(Some(v)) => {
                    self.config = v;
                    self.agents = discover_agents(&self.root, &self.config);
                    self.apply_theme(cx)
                }
                Ok(None) => {}
                Err(e) => self.notice = Some(format!("Could not refresh settings: {e:#}")),
            }
        }
        self.poll_sidebar(cx);
        self.poll_sidebar_menus(cx);
        self.poll_pairs(cx);
        self.poll_inline_visualizations(cx);
        self.poll_workspaces(cx);
        self.poll_files_ui(cx);
        self.poll_search(cx);
        self.poll_mentions(cx);
        self.poll_side_chats(cx);
        self.poll_transcript(cx);
        self.poll_mcp_apps(cx);
        self.poll_projects(cx);
        self.poll_activity(cx);
        self.poll_progress(cx);
        self.poll_browser(cx);
        self.poll_openma(cx);
        self.poll_schedules(cx);
        self.poll_agent_setup(cx);
        self.poll_agent_updates(cx);
        self.poll_runtime_updates(cx);
        self.poll_composer_auth(cx);
        let mut events = vec![];
        if let Some(r) = &self.runtime {
            while let Ok(e) = r.try_recv() {
                events.push(e);
            }
        }
        if events.is_empty() {
            return;
        }
        for e in events {
            self.event(e, cx);
        }
        self.refresh();
        if self.follow {
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
    }
    fn event(&mut self, e: Event, cx: &mut Context<Self>) {
        self.runtime_update_event(&e,cx);
        if self.side_chat_event(&e, cx) {
            return;
        }
        self.project_runtime_event(&e);
        if self
            .openma
            .runner
            .as_ref()
            .is_some_and(|r| r.handle_runtime_event(&e))
        {
            return;
        }
        if let Some(id) = e.local_id() {
            if let Err(error) = self.hydrate_session_history(id) {
                self.notice = Some(format!("Could not load history: {error:#}"));
            }
        }
        self.schedule_event(&e);
        match e {
            Event::Initialized { local_id, response } => {
                self.chats.entry(local_id).or_default().initialized = response;
            }
            Event::SessionReady {
                local_id,
                session_id,
                response,
            } => {
                let chat = self.chats.entry(local_id.clone()).or_default();
                let was_ready = chat.ready;
                chat.ready = true;
                chat.disposed = false;
                chat.starting = false;
                chat.session_id = session_id.clone();
                session_auth::ready(chat, &response);
                chat.config = crate::composer_logic::response_options(&response);
                chat.commands =
                    crate::composer_logic::normalize_commands(&response["availableCommands"]);
                if !was_ready {
                    chat.pending_config = self
                        .composer_state
                        .overrides
                        .get(&local_id)
                        .into_iter()
                        .flatten()
                        .filter(|(id, value)| {
                            !chat
                                .config
                                .iter()
                                .any(|o| o["id"] == id.as_str() && o["currentValue"] == **value)
                        })
                        .map(|(id, value)| (id.clone(), value.clone()))
                        .collect();
                }
                self.continue_session_startup(&local_id);
            }

            Event::BackgroundProcess {
                canonical: None, ..
            } => {}
            Event::BackgroundProcess {
                local_id,
                turn_id,
                canonical: Some(canonical),
                ..
            } => {
                let chat = self.chats.entry(local_id).or_default();
                if canonical["event_id"]
                    .as_str()
                    .is_some_and(|id| chat.canonical_ids.contains(id))
                {
                    return;
                }
                transcript::update_meta(chat, "openma_event", &canonical, transcript::now());
                if let Some(turn) = turn_id {
                    project(chat, &turn, canonical);
                }
            }
            Event::Update {
                local_id,
                turn_id,
                params,
                trusted_canonical,
            } => {
                let update = params.get("update").unwrap_or(&params);
                let chat = self.chats.entry(local_id).or_default();
                let canonical = trusted_canonical.unwrap_or_else(|| params.clone());
                if canonical["event_id"]
                    .as_str()
                    .is_some_and(|id| chat.canonical_ids.contains(id))
                {
                    return;
                }
                apply_update(chat, update);
                transcript::update_meta(chat, "openma_event", &canonical, transcript::now());
                if let Some(turn) = turn_id {
                    project(chat, &turn, canonical);
                }
            }
            Event::TurnStarted {
                local_id,
                turn_id,
                prompt,
            } => {
                let c = self.chats.entry(local_id).or_default();
                if turn_id.starts_with("control-") {
                    begin_control_turn(c, &turn_id);
                } else if !c.projectors.contains_key(&turn_id) {
                    let text = prompt
                        .iter()
                        .filter_map(|p| p["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    begin_turn(c, &turn_id, &text, json!({}));
                }
                c.running = true;
                c.error = None;
                transcript::update_meta(
                    c,
                    "turn_started",
                    &json!({"turn_id":turn_id}),
                    transcript::now(),
                );
            }
            Event::PromptQueued {
                local_id,
                turn_id,
                prompt,
            } => {
                self.chats
                    .entry(local_id)
                    .or_default()
                    .queued_wire
                    .insert(turn_id, prompt);
            }
            Event::TurnComplete {
                local_id,
                turn_id,
                result,
            } => {
                let c = self.chats.entry(local_id.clone()).or_default();
                c.running = false;
                c.requests.clear();
                transcript::update_meta(
                    c,
                    "turn_complete",
                    &json!({"turn_id":turn_id,"result":result}),
                    transcript::now(),
                );
            }
            Event::Request {
                local_id,
                request_id,
                method,
                params,
            } => {
                if let Some(result) = crate::composer_logic::auto_permission_reply(
                    &method,
                    &params,
                    self.config["default"]["permission_mode"]
                        .as_str()
                        .unwrap_or("ask"),
                ) {
                    self.command(Command::Reply {
                        local_id,
                        request_id,
                        result,
                    });
                    return;
                }
                self.initialize_request(&local_id, &request_id, &method, &params, cx);
                let chat = self.chats.entry(local_id).or_default();
                chat.requests.retain(|(id, _, _)| id != &request_id);
                chat.requests.push((request_id, method, params));
            }
            Event::Response {
                local_id,
                method,
                result,
            } => {
                let c = self.chats.entry(local_id.clone()).or_default();
                if result["configOptions"].is_array() {
                    let options = crate::composer_logic::response_options(&result);
                    session_auth::config(c, &options);
                    c.config = options
                }
                if method == "session/set_mode" {
                    if result["modes"].is_object() {
                        let options = crate::composer_logic::response_options(&result);
                    session_auth::config(c, &options);
                    c.config = options;
                    }
                }
                if method == "session/set_config_option" || method == "session/set_mode" {
                    c.configuring = false;
                    self.continue_session_startup(&local_id);
                } else if method == "authenticate" {
                    c.messages.push(Message {
                        kind: "notice".into(),
                        text: "Authentication response received. Retry your prompt to continue."
                            .into(),
                        key: Uuid::new_v4().to_string(),
                        detail: result,
                    });
                }
            }

            Event::Error {
                local_id,
                turn_id,
                error,
            } => {
                if error["code"] == -32800
                    && turn_id.as_ref().is_some_and(|id| {
                        !self
                            .chats
                            .get(&local_id)
                            .and_then(|c| c.turn_meta.get(id))
                            .is_some_and(|t| t.status == "running")
                    })
                {
                    return;
                }
                let agent_id = self.sessions.iter().find(|s| s.id == local_id).map(|s| s.agent_id.clone());
                let c = self.chats.entry(local_id.clone()).or_default();
                c.running = false;
                c.starting = false;
                if c.configuring {
                    c.configuring = false;
                    c.ready = false;
                }
                c.error = Some(
                    error["message"]
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| error.to_string()),
                );
                session_auth::raw_error(c, &error, agent_id.as_deref());
                transcript::update_meta(
                    c,
                    "session_error",
                    &json!({"turn_id":turn_id,"error":error}),
                    transcript::now(),
                );
            }
            Event::Exited { local_id, code } => {
                let c = self.chats.entry(local_id).or_default();
                c.disposed = true;
                c.ready = false;
                c.starting = false;
                if c.running {
                    c.error = Some(format!(
                        "Agent process exited ({code:?}). The unfinished turn was interrupted."
                    ));
                }
                c.running = false;
            }
            Event::SnapshotState {
                local_id,
                active_turn_id,
                active_prompt,
                queued,
                ready,
            } => {
                let c = self.chats.entry(local_id).or_default();
                c.ready = ready;
                c.running = active_turn_id.is_some();
                if let (Some(id), Some(prompt)) = (active_turn_id, active_prompt) {
                    if id.starts_with("control-") {
                        begin_control_turn(c, &id);
                    } else if !c.projectors.contains_key(&id) {
                        let text = prompt
                            .iter()
                            .filter_map(|p| p["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n");
                        begin_turn(c, &id, &text, json!({}));
                    }
                }
                c.queued_ids = queued.iter().map(|(id, _)| id.clone()).collect();
                for (id, prompt) in queued {
                    c.queued_wire.insert(id.clone(), prompt.clone());
                    if !c.projectors.contains_key(&id) {
                        let text = prompt
                            .iter()
                            .filter_map(|p| p["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n");
                        begin_turn(c, &id, &text, json!({}));
                    }
                }
            }
            Event::QueueChanged { local_id, turn_ids } => {
                self.chats.entry(local_id).or_default().queued_ids = turn_ids;
            }
            Event::Steering {
                local_id,
                turn_id,
                active_turn_id,
                outcome,
                canonical,
                ..
            } => {
                if outcome == "injected" {
                    let event = canonical.unwrap_or(Value::Null);
                    let c = self.chats.entry(local_id).or_default();
                    c.messages.retain(|m| m.key != turn_id);
                    c.projectors.remove(&turn_id);
                    c.projection_indices = c
                        .messages
                        .iter()
                        .enumerate()
                        .filter(|(_, m)| m.kind == "projection")
                        .map(|(i, m)| (m.key.clone(), i))
                        .collect();
                    if let Some(active) = active_turn_id {
                        transcript::update_meta(c,"openma_event",&event,transcript::now());
                        project(c, &active, event);
                    }
                }
            }
            Event::PermissionDecision { .. }
            | Event::CancelRequested { .. }
            | Event::TerminalOutput { .. }
            | Event::TerminalExited { .. } => {}
            Event::RequestResolved {
                local_id,
                request_id,
            } => {
                if let Some(c) = self.chats.get_mut(&local_id) {
                    c.requests.retain(|(id, _, _)| id != &request_id);
                }
            }
            Event::Stderr { local_id, text } => {
                let c = self.chats.entry(local_id).or_default();
                if text.to_lowercase().contains("error") {
                    c.error = Some(text);
                }
            }
        }
    }
    fn choose_folder(&mut self, create_project: bool, cx: &mut Context<Self>) {
        let task = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose workspace".into()),
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = task.await {
                if let Some(p) = paths.first() {
                    weak.update(cx, |s, cx| {
                        s.cwd = p.clone();
                        if create_project {
                            if let Some(store) = &s.store {
                                let id = Uuid::new_v4().to_string();
                                let name = p
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .to_string();
                                match store.save_project(&ProjectInput {
                                    id: id.clone(),
                                    name,
                                    source_folders: vec![p.display().to_string()],
                                    primary_folder: Some(p.display().to_string()),
                                }) {
                                    Ok(_) => {
                                        s.project = Some(id);
                                        s.refresh();
                                    }
                                    Err(e) => s.notice = Some(e.to_string()),
                                }
                            }
                        }
                        s.popup = None;
                        cx.notify();
                    })
                    .ok();
                }
            }
        })
        .detach();
    }
    fn attach(&mut self, cx: &mut Context<Self>) {
        let task = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach files".into()),
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = task.await {
                weak.update(cx, |s, cx| {
                    s.merge_attachments(paths, cx);
                })
                .ok();
            }
        })
        .detach();
    }
    fn open_link(&mut self, url: &str, cx: &mut Context<Self>) {
        if url.starts_with("http://") || url.starts_with("https://") {
            let local = backchat_core::browser::is_local_url(url);
            let policy = self.config["browser"][if local {
                "local_link_target"
            } else {
                "web_link_target"
            }]
            .as_str()
            .unwrap_or(if local { "in_app" } else { "external" });
            if policy == "in_app" {
                self.open_browser_url(url, cx)
            } else {
                cx.open_url(url)
            }
        } else if url.starts_with("mailto:") {
            cx.open_url(url)
        } else {
            let path = if let Ok(url) = url::Url::parse(url) {
                url.to_file_path()
                    .unwrap_or_else(|_| PathBuf::from(url.path()))
            } else {
                self.cwd.join(url)
            };
            if path.exists() {
                self.right = true;
                self.load_files(path.parent().unwrap_or(&self.cwd).to_path_buf());
                self.open_file(path.clone(), path.is_dir());
            } else {
                self.notice = Some(format!("Could not open {}: file not found", path.display()));
            }
        }
        cx.notify();
    }
    fn submit_form(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let text = self.form.read(cx).text();
        match self.popup.clone() {
            Some(Popup::Rename(id)) => {
                if text.trim().is_empty() {return;}
                if self.rename_pair(&id, text.trim(), cx)
                    || self.rename_openma(&id, text.trim(), cx)
                {
                    return;
                }
                if let Some(s) = &self.store {
                    if let Err(e) = s.rename_session(&id, text.trim()) {
                        self.notice = Some(e.to_string());cx.notify();return;
                    }
                }
                self.refresh();
                self.close_rename(w,cx);
            }
            Some(Popup::AddAgent) => match serde_json::from_str::<Value>(&text) {
                Ok(a) => {
                    let mut agents = self.config["agents"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    agents.push(a);
                    self.patch(json!({"agents":agents}), cx);
                    self.popup = None;
                }
                Err(e) => self.notice = Some(format!("Agent configuration is not valid JSON: {e}")),
            },
            Some(Popup::Mcp) => match serde_json::from_str::<Value>(&text) {
                Ok(v) => {
                    self.patch(json!({"mcp_servers":v}), cx);
                    self.popup = None;
                }
                Err(e) => self.notice = Some(format!("MCP configuration is not valid JSON: {e}")),
            },
            _ => {}
        }
        cx.notify();
    }
    fn show_form(&mut self, p: Popup, text: String, w: &mut Window, cx: &mut Context<Self>) {
        let rename=matches!(p,Popup::Rename(_));
        if rename {self.rename_dialog.return_focus=w.focused(cx);}
        let label=self.tr("Rename","重命名").to_string();
        let l=self.layout();
        self.form.update(cx, |i, cx| {
            i.multiline=!rename;i.enter_inserts_newline=!rename;i.center_single_line=rename;
            i.min_height=if rename{l.dialog.input_height}else{l.px(24.)};i.max_height=if rename{l.dialog.input_height}else{l.px(240.)};
            i.padding_inline=if rename{l.dialog.input_padding}else{0.};
            i.font_size=if rename{l.type_scale.body}else{l.type_scale.ui};i.line_height=l.type_scale.ui_leading;i.accessible_label=rename.then(||label.into());
            i.set_text(text,cx);if rename{i.select_bytes(0..i.content.len(),cx);}
        });
        self.popup = Some(p);
        w.focus(&self.form.read(cx).focus);
        cx.notify();
    }
    fn button(&self, id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
        let label = label.into();
        let id = id.into();
        let accessible_label = match id.as_ref() {
            "sidebar-toggle" => if self.sidebar { "Collapse sidebar" } else { "Expand sidebar" },
            "history-back" => self.tr("Back", "后退"),
            "history-forward" => self.tr("Forward", "前进"),
            "attach" => self.tr("Attach files", "添加文件"),
            _ => label.as_ref(),
        }.to_owned();
        let disabled = (id.as_ref() == "history-back" && self.nav_index == 0)
            || (id.as_ref() == "history-forward" && self.nav_index + 1 == self.nav_history.len());
        self.named_button(id, label, accessible_label, disabled)
    }
    fn named_button(&self, id: impl Into<SharedString>, label: impl Into<SharedString>, accessible_label: impl Into<String>, disabled: bool) -> Stateful<Div> {
        let t = self.theme;
        let l = self.layout();
        let id = id.into();
        let label = label.into();
        div()
            .id(ElementId::Name(id.clone()))
            .when(!disabled, |div| div.focusable().tab_stop(true))
            .child(crate::accessibility::marker(id.to_string(), accesskit::Role::Button, accessible_label, None, disabled))
            .flex()
            .items_center()
            .justify_center()
            .h(px(l.control.height))
            .min_w(px(l.control.height))
            .px(px(l.control.padding_inline))
            .rounded(px(l.control.radius))
            .text_size(px(l.type_scale.ui))
            .line_height(px(l.type_scale.ui_leading))
            .cursor_pointer()
            .text_color(t.control.foreground)
            .hover(move |s| s.bg(t.control.hover).text_color(t.control.active))
            .when(!label.is_empty(), |d| d.child(label))
    }
    fn row(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        active: bool,
    ) -> Stateful<Div> {
        let t = self.theme;
        let l = self.layout();
        let label = label.into();
        let id = id.into();
        div()
            .id(ElementId::Name(id.clone()))
            .focusable().tab_stop(true)
            .child(crate::accessibility::marker(id.to_string(), accesskit::Role::Button, label.to_string(), Some(active), false))
            .flex()
            .items_center()
            .gap(px(l.sidebar.column_gap))
            .h(px(l.sidebar.navigation_height))
            .px(px(l.sidebar.content_inset))
            .rounded(px(l.control.radius))
            .text_size(px(l.type_scale.ui))
            .line_height(px(l.type_scale.ui_leading))
            .text_color(if active { t.text.primary } else { t.text.muted })
            .cursor_pointer()
            .when(active, |s| s.bg(t.surface.selected))
            .hover(move |s| s.bg(t.control.hover).text_color(t.text.primary))
            .when(!label.is_empty(), |d| d.child(label))
    }
    fn section(&self, title: &str) -> Div {
        div()
            .mt_5()
            .mb_2()
            .px_2()
            .text_size(px(11.))
            .text_color(self.theme.subtle)
            .child(title.to_owned())
    }
    fn nav(
        &self,
        page: Page,
        label: &str,
        icon_name: &'static str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let target = page.clone();
        self.sidebar_grid(format!("nav-{label}"), 0, self.page == page)
            .child(crate::accessibility::marker(format!("nav-{label}"), accesskit::Role::Link, label.to_string(), Some(self.page == page), false))
            .child(icon(icon_name, self.layout().sidebar.icon).text_color(self.theme.text.subtle))
            .child(div().flex_1().min_w_0().truncate().child(label.to_string()))
            .child(
                div()
                    .w(px(self.layout().sidebar.action_size))
                    .flex_shrink_0(),
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                s.page = target.clone();
                s.popup = None;
                cx.notify();
            }))
    }
    fn history_move(&mut self, delta: isize, w: &mut Window, cx: &mut Context<Self>) {
        let index = self
            .nav_index
            .saturating_add_signed(delta)
            .min(self.nav_history.len().saturating_sub(1));
        if index == self.nav_index {
            return;
        }
        self.nav_index = index;
        let (page, id) = self.nav_history[index].clone();
        if page == Page::Chat && !id.starts_with("draft") {
            self.open_session(id, w, cx)
        } else {
            self.active = id;
            self.page = page;
            self.popup = None;
            self.input.update(cx, |i, cx| {
                i.set_text(
                    self.drafts.get(&self.active).cloned().unwrap_or_default(),
                    cx,
                )
            });
            cx.notify();
        }
    }
    fn render_chat(&self, cx: &Context<Self>) -> Div {
        if self.is_pair() {
            return self.render_pair(cx);
        }
        if self.is_openma() {
            return self.render_openma_chat(cx);
        }
        let l = self.layout();
        let chat = self.chats.get(&self.active);
        let title = self
            .sessions
            .iter()
            .find(|s| s.id == self.active)
            .map(|s| crate::title_text::plain(&s.title))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(||self.tr("New chat","新建对话").into());
        let mut col = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full();
        col = col.child(
            div()
                .h(px(if self.active.starts_with("draft") {
                    l.shell.sidebar_spacer
                } else {
                    l.shell.chat_header_height
                }))
                .flex_shrink_0()
                .mb(px(if self.active.starts_with("draft") {
                    l.shell.stage_inset
                } else {
                    0.
                }))
                .on_mouse_down(MouseButton::Left, |event, w, _| {
                    if event.click_count == 2 {
                        w.zoom_window()
                    } else {
                        w.start_window_move()
                    }
                })
                .px_4()
                .flex()
                .items_center()
                .gap_2()
                .when(!self.sidebar, |d| {
                    d.pl(px(l.shell.chrome_anchor
                        + 3. * l.control.height
                        + l.shell.chrome_gap
                        + l.shell.history_gap
                        + l.px(12.)))
                })
                .child(div().flex_1().min_w_0().flex().items_center().gap(px(l.px(6.)))
                    .child(div().max_w(px((self.viewport_width*0.42).min(l.px(512.)))).text_size(px(l.type_scale.ui)).line_height(px(l.type_scale.ui_leading)).font_weight(FontWeight::MEDIUM).truncate().child(title))
                    .children(self.sessions.iter().find(|r|r.id==self.active).and_then(|r|r.external_client.as_ref()).map(|client| self.render_external_badge("topbar-external",client,cx)))
                    .children(self.render_runtime_update_control(cx))
                    .when(!self.active.starts_with("draft"),|d|d.child(self.render_topbar_trigger(cx))))
                .when(
                    !self.active.starts_with("draft") && !self.terminal_panel.open,
                    |d| {
                        d.child(
                            self.button("open-terminal", "")
                                .child(icon("terminal.svg", 14.).text_color(self.theme.muted))
                                .on_click(cx.listener(|s, _, w, cx| s.toggle_terminal(w, cx))),
                        )
                    },
                )
                .when(!self.active.starts_with("draft"), |d| {
                    d.child(
                        self.button("task-resources", "")
                            .size(px(l.control.height))
                            .child(
                                icon("list-tree.svg", l.control.icon).text_color(self.theme.muted),
                            )
                            .on_click(cx.listener(|s, _, _, cx| s.toggle_resources(cx))),
                    )
                })
                .when(!self.active.starts_with("draft"), |d| {
                    d.child(
                        self.button("files-panel", "")
                            .child(icon("panel-right.svg", 16.).text_color(self.theme.muted))
                            .on_click(cx.listener(|s, e: &ClickEvent, w, cx| {
                                s.menu_anchor = Some(e.position());
                                s.popup = Some(Popup::SidePanel);
                                w.focus(&s.focus);
                                cx.notify()
                            })),
                    )
                }),
        );
        let mut transcript = div()
            .id("transcript")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(px(l.px(16.)))
            .on_scroll_wheel(cx.listener(|s, _: &ScrollWheelEvent, _, cx| {
                s.history_user_scroll(cx);
            }));
        let history_loading = self.history_ui.pages.get(&self.active)
            .is_some_and(|p| p.initial && p.loading)
            && chat.is_none_or(|c| c.messages.is_empty());
        if history_loading {
            transcript = transcript.child(div().size_full().flex().items_center().justify_center()
                .text_color(self.theme.muted)
                .child(crate::startup_loader::render("history-startup", self.theme, false)));
        } else if chat.is_none_or(|c| c.messages.is_empty()) {
            transcript = transcript.child(self.render_home(cx));
        } else if let Some(chat) = chat {
            let messages = self.render_transcript(chat, cx);
            transcript = transcript.child(messages);
        }
        let mut viewport = div().relative().flex_1().min_h_0().flex().flex_col().child(transcript);
        if let Some(status) = self.render_history_status(cx) { viewport = viewport.child(status); }
        col = col.child(viewport);

        if !self.follow {
            col = col.child(
                div().flex().justify_center().child(
                    self.button("scroll-bottom", "↓  Latest")
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.follow = true;
                            s.scroll.scroll_to_bottom();
                            cx.notify()
                        })),
                ),
            );
        }
        col.child(self.composer(cx))
    }
    fn message(&self, index: usize, m: &Message, cx: &Context<Self>) -> AnyElement {
        if m.kind == "projection" {
            let snapshot = &m.detail;
            let mut projection = div().flex().flex_col().gap_3();
            for (i, segment) in snapshot["timeline"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let kind = segment["kind"].as_str().unwrap_or("");
                let id = index * 10000 + i + 1000;
                let message = match kind {
                    "assistant_text" => Message {
                        kind: "assistant".into(),
                        text: segment["text"].as_str().unwrap_or("").into(),
                        key: segment["segmentId"].to_string(),
                        detail: segment.clone(),
                    },
                    "thought" => Message {
                        kind: "thought".into(),
                        text: segment["text"].as_str().unwrap_or("").into(),
                        key: segment["segmentId"].to_string(),
                        detail: segment.clone(),
                    },
                    "user_input" => Message {
                        kind: "user".into(),
                        text: segment["text"].as_str().unwrap_or("").into(),
                        key: segment["segmentId"].to_string(),
                        detail: segment.clone(),
                    },
                    "tool" => {
                        let tool = snapshot["tools"]
                            .as_array()
                            .and_then(|a| {
                                a.iter().find(|t| t["toolCallId"] == segment["toolCallId"])
                            })
                            .cloned()
                            .unwrap_or(Value::Null);
                        Message {
                            kind: "tool".into(),
                            text: format!(
                                "{}{}",
                                tool["title"].as_str().unwrap_or("Tool call"),
                                match tool["status"].as_str() {
                                    Some("failed") => " · Failed",
                                    Some("denied") => " · Not run",
                                    Some("cancelled") => " · Cancelled",
                                    Some("completed") => "",
                                    _ => " · Running",
                                }
                            ),
                            key: segment["toolCallId"].as_str().unwrap_or("").into(),
                            detail: tool,
                        }
                    }
                    "compaction" => Message {
                        kind: "tool".into(),
                        text: "Compacting context".into(),
                        key: id.to_string(),
                        detail: segment["compaction"].clone(),
                    },
                    _ => continue,
                };
                projection = projection.child(self.message(id, &message, cx));
            }
            if let Some(plan) = snapshot["plan"].as_array().filter(|p| !p.is_empty()) {
                let mut el = div().px_4().py_2().text_size(px(12.)).child("Plan");
                for entry in plan {
                    el = el.child(div().mt_1().text_color(self.theme.muted).child(format!(
                        "{} {}",
                        match entry["status"].as_str() {
                            Some("completed") => "✓",
                            Some("in_progress") => "◌",
                            Some("cancelled") => "×",
                            _ => "○",
                        },
                        entry["content"].as_str().unwrap_or("")
                    )));
                }
                projection = projection.child(el);
            }
            if let Some(doc) = snapshot.get("planDocument") {
                if let Some(markdown) = doc["markdown"].as_str() {
                    projection = projection.child(crate::markdown::render(markdown, self.theme));
                }
            }
            return projection.into_any_element();
        }

        if m.kind == "user" {
            let text = m.text.clone();
            return div()
                .id(("message", index))
                .flex()
                .justify_end()
                .child(
                    div()
                        .max_w(relative(0.88))
                        .rounded_2xl()
                        .bg(self.theme.panel)
                        .px_4()
                        .py_3()
                        .text_size(px(14.))
                        .child(m.text.clone())
                        .child(
                            div().mt_2().flex().justify_end().child(
                                self.button(format!("copy-{index}"), self.tr("Copy", "复制"))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            text.clone(),
                                        ))
                                    })),
                            ),
                        ),
                )
                .into_any_element();
        }
        if matches!(m.kind.as_str(), "thought" | "tool" | "plan" | "raw") {
            let key = format!("{}-{index}", self.active);
            let open = self.expanded.contains(&key);
            let detail = m.detail.clone();
            let label = match m.kind.as_str() {
                "thought" => self.tr("Thinking", "思考"),
                "tool" => m.text.as_str(),
                "plan" => self.tr("Plan", "计划"),
                _ => "Event",
            }
            .to_owned();
            return div()
                .id(("activity", index))
                .text_size(px(12.))
                .child(
                    self.button(
                        format!("activity-toggle-{index}"),
                        format!("{}  {}", if open { "⌄" } else { "›" }, label),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !s.expanded.remove(&key) {
                            s.expanded.insert(key.clone());
                        }
                        cx.notify()
                    })),
                )
                .when(open, |d| {
                    d.child(
                        div()
                            .ml_4()
                            .pl_3()
                            .border_l_1()
                            .border_color(self.theme.border)
                            .text_color(self.theme.muted)
                            .child(if m.kind == "thought" {
                                m.text.clone()
                            } else {
                                tool_detail(&m.detail)
                            }),
                    )
                    .child(
                        self.button(format!("raw-{index}"), "Inspect event")
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.popup = Some(Popup::Raw(detail.clone()));
                                cx.notify()
                            })),
                    )
                })
                .child(self.render_mcp_app(&m.detail, cx))
                .into_any_element();
        }
        let text = m.text.clone();
        let mut el = div()
            .id(("text", index))
            .px_4()
            .text_size(px(14.))
            .line_height(relative(1.6));
        if m.kind == "notice" {
            el = el.text_color(self.theme.subtle).text_size(px(12.));
        }
        el.child(crate::markdown::render_in(
            &m.text,
            self.theme,
            Some(&self.cwd),
        ))
        .child(
            div().flex().justify_end().child(
                self.button(format!("copy-{index}"), self.tr("Copy", "复制"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                    })),
            ),
        )
        .into_any_element()
    }
    fn permission_policy_label(&self) -> &str {
        let policy = self
            .sessions
            .iter()
            .find(|s| s.id == self.active)
            .and_then(|s| s.permission_policy.as_ref())
            .and_then(|p| serde_json::from_value(json!(p)).ok())
            .or(self.permission_policy);
        use backchat_core::runtime::PermissionPolicy::*;
        match policy {
            Some(AutoRead) => self.tr("Auto-approve reads", "自动批准读取"),
            Some(AutoEdit) => self.tr("Auto-approve edits", "自动批准编辑"),
            Some(AutoAll) => self.tr("Auto-approve all", "自动批准全部"),
            _ => self.tr("Ask each time", "每次询问"),
        }
    }
    fn composer(&self, cx: &Context<Self>) -> Div {
        let l = self.layout();
        if let Some((id, method, params)) = self
            .chats
            .get(&self.active)
            .and_then(|c| c.requests.first())
        {
            return div()
                .w_full()
                .max_w(px(l.composer.frame_width))
                .mx_auto()
                .mb_3()
                .px_3()
                .child(self.request_panel(id.clone(), method, params, cx));
        }
        let running = self
            .chats
            .get(&self.active)
            .is_some_and(|c| c.running || c.starting);
        let label = self
            .agents
            .iter()
            .find(|a| a.id == self.selected_agent)
            .map(|a| a.label.clone())
            .unwrap_or(self.tr("No harness setup", "尚未设置 harness").into());
        let mut panel = div()
            .relative()
            .w_full()
            .max_w(px(l.composer.frame_width))
            .mx_auto()
            .mb(px(l.shell.stage_inset))
            .px(px(l.composer.frame_inline));
        panel = panel.child(self.render_composer_progress(cx));
        if !self.mention_candidates(cx).is_empty() {
            panel = panel.child(
                div()
                    .absolute()
                    .bottom(relative(1.))
                    .left(px(l.composer.frame_inline))
                    .right(px(l.composer.frame_inline))
                    .child(self.render_mentions(cx)),
            );
        } else if !self.visible_slash(cx).is_empty() {
            panel = panel.child(
                div()
                    .absolute()
                    .bottom(relative(1.))
                    .left(px(l.composer.frame_inline))
                    .right(px(l.composer.frame_inline))
                    .child(self.render_slash_picker(cx)),
            );
        }
        if let Some(kind) = &self.suggestion {
            panel = panel.child(self.suggestion_choices(kind, cx));
        }
        let mut box_el = div()
            .rounded(px(l.composer.radius))
            .border(px(l.composer.border))
            .border_color(self.theme.surface.panel_border)
            .bg(self.theme.surface.panel)
            .px(px(l.composer.padding_inline))
            .py(px(l.composer.padding_block));
        if let Some(t) = &self.template {
            box_el = box_el.child(
                div()
                    .flex()
                    .justify_between()
                    .text_size(px(14.))
                    .child(t["before"].as_str().unwrap_or("").to_string())
                    .child(self.button("remove-template", "×").on_click(cx.listener(
                        |s, _, _, cx| {
                            if let Some(t) = s.template.take() {
                                let text = format!(
                                    "{}{}{}",
                                    t["before"].as_str().unwrap_or(""),
                                    s.input.read(cx).text(),
                                    t["after"].as_str().unwrap_or("")
                                );
                                s.input.update(cx, |i, cx| {
                                    i.placeholder = "Ask anything…".into();
                                    i.set_text(text, cx)
                                });
                            }
                            cx.notify()
                        },
                    ))),
            );
        }
        if let Some(command) = self
            .composer_state
            .skills
            .get(&self.active)
            .or_else(|| self.composer_state.armed.get(&self.active))
        {
            box_el = box_el.child(
                self.button(
                    "composer-command-chip",
                    format!("/{}  ×", command["name"].as_str().unwrap_or("")),
                )
                .bg(self.theme.surface.selected)
                .on_click(cx.listener(|s, _, _, cx| {
                    s.composer_state.skills.remove(&s.active);
                    s.composer_state.armed.remove(&s.active);
                    s.update_composer_keys(cx);
                    cx.notify()
                })),
            );
        }
        if let Some(annotations) = self.render_prompt_annotations(cx) {
            box_el = box_el.child(annotations);
        }
        if self
            .mentions
            .references
            .get(&self.active)
            .is_some_and(|r| !r.is_empty())
        {
            box_el = box_el.child(self.render_references(cx));
        }
        let auth_probe = if !self.is_pair() && !self.is_openma() && self.input.read(cx).text().is_empty() && !self.composer_state.skills.contains_key(&self.active) {
            self.composer_auth_input_presentation().2
        } else {None};
        box_el = box_el.child(
            div()
                .px(px(l.composer.body_inline))
                .pt(px(l.composer.body_offset))
                .letter_spacing(px(l.px(-0.28)))
                .child(div().relative().child(self.input.clone()).when_some(auth_probe,|d,text|d.child(
                    div().absolute().left_0().top_0().max_w_full().overflow_hidden()
                        .child(crate::chat_animation::shimmer_status("composer-harness-probe",text,self.theme,l.type_scale.body,l.type_scale.prose_leading))
                ))),
        );
        if let Some(t) = &self.template {
            box_el = box_el.child(
                div()
                    .text_size(px(14.))
                    .child(t["after"].as_str().unwrap_or("").to_string()),
            );
        }
        if !self.attachments.is_empty() {
            box_el = box_el.child(self.render_draft_attachments(cx));
        }
        let mut footer = div()
            .flex()
            .items_center()
            .gap_1()
            .h(px(l.control.height))
            .mt(px(l.composer.section_gap))
            .child(
                self.button("attach", "")
                    .child(icon("plus.svg", l.control.icon).text_color(self.theme.muted))
                    .on_click(cx.listener(|s, _, _, cx| s.attach(cx))),
            );
        let options = self.composer_options();
        let mode = crate::composer_logic::permission_option(&options);
        let mode_label = mode.map(config_label).unwrap_or_else(|| {
            match self.config["default"]["permission_mode"].as_str() {
                Some("auto") => self.tr("Full access", "完全访问"),
                Some("read_only") => self.tr("Read-only", "只读"),
                _ => self.tr("Ask each time", "每次询问"),
            }
            .to_string()
        });
        let mode_id = mode.and_then(|o| o["id"].as_str()).map(str::to_owned);
        footer = footer.child(
            self.composer_menu_trigger("permissions", "", cx)
                .flex()
                .items_center()
                .gap_1()
                .child(
                    icon(
                        if mode.is_some() {
                            "shield-check.svg"
                        } else {
                            "shield-ask.svg"
                        },
                        l.control.icon,
                    )
                    .text_color(self.theme.muted),
                )
                .child(mode_label)
                .child(icon("chevron-down.svg", l.control.icon).text_color(self.theme.subtle))
                .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                    s.menu_anchor = Some(e.position());
                    s.popup = Some(
                        mode_id
                            .clone()
                            .map(Popup::Config)
                            .unwrap_or(Popup::Permissions),
                    );
                    w.focus(&s.focus);
                    cx.notify()
                })),
        );
        footer = footer.child(self.render_goal_chip(cx));
        for option in crate::composer_logic::inline_options(&options) {
            let id = option["id"].as_str().unwrap_or("").to_string();
            let boolean = option["type"] == "boolean";
            let current = option["currentValue"].clone();
            let name = if boolean {
                option["name"].as_str().unwrap_or("").to_string()
            } else {
                config_label(&option)
            };
            footer = footer.child(
                self.composer_menu_trigger(format!("config-{id}"), &name, cx)
                    .when(boolean && current == true, |d| {
                        d.bg(self.theme.control.open)
                    })
                    .when(!boolean, |d| {
                        d.child(
                            icon("chevron-down.svg", l.control.icon).text_color(self.theme.subtle),
                        )
                    })
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                        if boolean {
                            s.set_composer_config(id.clone(), json!(current != true), cx)
                        } else {
                            s.menu_anchor = Some(e.position());
                            s.popup = Some(Popup::Config(id.clone()));
                            w.focus(&s.focus);
                            cx.notify()
                        }
                    })),
            );
        }
        let summary = options
            .iter()
            .find(|o| o["category"] == "model")
            .or_else(|| options.iter().find(|o| o["category"] == "thought_level"))
            .map(config_label)
            .unwrap_or_else(|| {
                if self.selected_agent.is_empty() {
                    self.tr("No harness setup", "尚未设置 harness").into()
                } else {
                    self.tr("Configure", "配置").into()
                }
            });
        footer = footer.child(div().flex_1()).child(
            self.composer_menu_trigger("agent-picker", "", cx)
                .flex()
                .gap_1()
                .when(!self.selected_agent.is_empty(), |d| {
                    d.child(icon("bot.svg", l.control.icon).text_color(self.theme.subtle))
                })
                .child(self.render_composer_summary(summary, cx))
                .child(icon("chevron-down.svg", l.control.icon).text_color(self.theme.subtle))
                .on_click(cx.listener(|s, e: &ClickEvent, w, cx| {
                    s.menu_anchor = Some(e.position());
                    s.popup = Some(Popup::Run);
                    w.focus(&s.focus);
                    cx.notify()
                })),
        );
        let has_content = !self.composer_submit_text(cx).trim().is_empty()
            || !self.attachments.is_empty()
            || self
                .mentions
                .references
                .get(&self.active)
                .is_some_and(|r| !r.is_empty())
            || !self.prompt_annotations(&self.active).is_empty();
        let stop_primary = running && !has_content;
        let send_disabled = !stop_primary && (!has_content || self.composer_auth_blocks_send());
        footer = footer.child(self.render_composer_auth_controls(cx)).child(
            self.named_button("send", if stop_primary { "■" } else { "↵" },
                if stop_primary { self.tr("Stop", "停止") } else { self.tr("Send (Enter)", "发送（Enter）") }, send_disabled)
                .when(stop_primary || has_content, |d| {
                    d.bg(if stop_primary {
                        self.theme.bubble
                    } else {
                        self.theme.fg
                    })
                    .text_color(self.theme.bg)
                })
                .when(send_disabled, |d| d.opacity(0.35))
                .on_click(cx.listener(move |s, _, w, cx| {
                    if stop_primary {
                        s.command(Command::Cancel {
                            local_id: s.active.clone(),
                        })
                    } else {
                        s.send(false, w, cx)
                    }
                    cx.notify()
                })),
        );
        box_el = box_el.child(footer).drag_over::<ExternalPaths>({
            let color = self.theme.brand;
            move |d, _, _, _| d.border_color(color)
        });
        panel = panel.child(
            box_el.on_drop(cx.listener(|s, paths: &ExternalPaths, w, cx| {
                s.merge_attachments(paths.paths().to_vec(), cx);
                w.focus(&s.input.read(cx).focus);
            })),
        );
        panel.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .mt(px(l.composer.footer_gap))
                .px(px(l.composer.footer_inline))
                .h(px(l.control.height))
                .text_size(px(l.type_scale.ui))
                .text_color(self.theme.muted)
                .child(
                    self.composer_menu_trigger("runtime-location", "", cx)
                        .flex()
                        .items_center()
                        .pl_0().pr(px(6.)).gap_1()
                        .child(self.composer_footer_icon("monitor.svg"))
                        .child(self.runtime_location_label())
                        .child(icon("chevron-down.svg", 10.).text_color(self.theme.subtle))
                        .on_click(cx.listener(|s, e: &ClickEvent, w, cx| {
                            s.menu_anchor = Some(e.position());
                            s.popup = Some(Popup::RuntimeLocations);
                            s.load_runtime_locations(cx);
                            w.focus(&s.focus);
                            cx.notify()
                        })),
                )
                .child(self.render_composer_project_footer(cx)),
        )
    }
    fn suggestion_choices(&self, kind: &str, cx: &Context<Self>) -> Div {
        let flows: Value =
            serde_json::from_str(include_str!("assets/suggestion-flows.json")).unwrap();
        let locale = if self.zh() { "zh-CN" } else { "en" };
        let f = &flows[kind][locale];
        let prefix = f["prefix"].as_str().unwrap_or("");
        let mut list = div()
            .mb_2()
            .p_3()
            .rounded_xl()
            .bg(self.theme.panel)
            .border_1()
            .border_color(self.theme.border)
            .child(
                self.button(
                    "suggestions-back",
                    self.tr("← Back to suggestions", "← 返回建议"),
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    s.suggestion = None;
                    cx.notify()
                })),
            );
        for (index, t) in f["templates"].as_array().into_iter().flatten().enumerate() {
            let before = format!(
                "{prefix}{}{}",
                if self.zh() { "" } else { " " },
                t["before"].as_str().unwrap_or("")
            );
            let after = t["after"].as_str().unwrap_or("").to_string();
            let slot = t["slot"].as_str().unwrap_or("").to_string();
            let label = format!("{before}[{slot}]{after}");
            let template = json!({"before":before,"after":after,"slot":slot});
            list = list.child(
                self.row(format!("suggestion-template-{index}"), label, false)
                    .h_auto()
                    .py_2()
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.template = Some(template.clone());
                        s.suggestion = None;
                        s.input.update(cx, |i, cx| {
                            i.placeholder = slot.clone().into();
                            i.set_text("", cx)
                        });
                        w.focus(&s.input.read(cx).focus);
                        cx.notify()
                    })),
            );
        }
        list
    }
    fn render_settings(&self, key: &str, cx: &Context<Self>) -> Div {
        if key.starts_with("project:") {
            return self.render_project_settings(cx);
        }
        if key == "activity" {
            return self.render_activity_settings(cx);
        }
        if key == "browser" {
            return self.render_browser_settings(cx);
        }
        if key == "archive" {
            return self.render_archived_settings(cx);
        }
        if key == "mcp-servers" {
            return self.render_mcp_settings(cx);
        }
        if key == "openma" {
            return self.render_openma_settings(cx);
        }
        if key == "agents" {
            return self.render_agent_setup(cx);
        }
        if key == "appearance" {
            return self.render_appearance(cx);
        }
        if key == "about" {
            return self.render_about(cx);
        }
        let mut content = div()
            .max_w(px(920.))
            .w_full()
            .mx_auto()
            .p_6()
            .flex()
            .flex_col()
            .gap_4();
        let title = match key {
            "activity" => self.tr("Activity", "活动"),
            "agents" => self.tr("Agents", "智能体"),
            "appearance" => self.tr("Appearance", "外观"),
            "browser" => self.tr("Browser", "浏览器"),
            "mcp-servers" => self.tr("MCP servers", "MCP 服务器"),
            "archive" => self.tr("Archived chats", "已归档对话"),
            "openma" => "OpenMA",
            _ => self.tr("About", "关于"),
        };
        content = content.child(
            div()
                .text_size(px(24.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        );
        match key {
            "appearance" => {
                for (label, field, choices) in [
                    (
                        self.tr("Theme", "主题"),
                        "theme",
                        vec![("system", "System"), ("light", "Light"), ("dark", "Dark")],
                    ),
                    (
                        self.tr("Language", "语言"),
                        "language",
                        vec![
                            ("system", "System"),
                            ("en", "English"),
                            ("zh-CN", "简体中文"),
                        ],
                    ),
                    (
                        self.tr("Font size", "字体大小"),
                        "font_size",
                        vec![("sm", "Small"), ("md", "Medium"), ("lg", "Large")],
                    ),
                    (
                        self.tr("Density", "密度"),
                        "density",
                        vec![
                            ("compact", "Compact"),
                            ("default", "Default"),
                            ("roomy", "Roomy"),
                        ],
                    ),
                ] {
                    let mut options = div().flex().gap_3();
                    for (value, label) in choices {
                        let selected = self.config["appearance"][field] == value;
                        options = options.child(
                            self.button(format!("appearance-{field}-{value}"), label)
                                .border_1()
                                .border_color(if selected {
                                    self.theme.brand
                                } else {
                                    self.theme.border
                                })
                                .bg(self.theme.panel)
                                .px_4()
                                .py_3()
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.setting("appearance", field, json!(value), cx)
                                })),
                        );
                    }
                    content = content.child(div().child(self.section(label)).child(options));
                }
                content = content.child(
                    div()
                        .p_4()
                        .rounded_lg()
                        .bg(self.theme.panel)
                        .text_size(px(12.))
                        .child("Backchat Light / Backchat Dark"),
                );
            }
            "agents" => {
                content=content.child(div().flex().gap_2().child(self.button("agent-recheck","Check again").on_click(cx.listener(|s,_,_,cx|{s.agents=discover_agents(&s.root,&s.config);cx.notify()}))).child(self.button("custom-agent","Add custom agent server").on_click(cx.listener(|s,_,w,cx|s.show_form(Popup::AddAgent,serde_json::to_string_pretty(&json!({"id":"custom-agent","label_override":"Custom agent","command_override":"/absolute/path/to/acp-agent","args_override":[],"env":[],"enabled":true})).unwrap(),w,cx)))));
                for a in &self.agents {
                    let id = a.id.clone();
                    let enabled = a.enabled;
                    let installed = a.installed;
                    let command = a.command.clone();
                    let mut row = div()
                        .p_4()
                        .rounded_lg()
                        .border_1()
                        .border_color(self.theme.border)
                        .bg(self.theme.panel)
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .items_center()
                                .child(
                                    div().child(a.label.clone()).child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(self.theme.subtle)
                                            .child(a.id.clone()),
                                    ),
                                )
                                .child(
                                    self.button(
                                        format!("agent-enable-{}", a.id),
                                        if enabled { "Enabled" } else { "Disabled" },
                                    )
                                    .on_click(cx.listener(
                                        move |s, _, _, cx| {
                                            let mut agents = s.config["agents"]
                                                .as_array()
                                                .cloned()
                                                .unwrap_or_default();
                                            if let Some(v) =
                                                agents.iter_mut().find(|v| v["id"] == id)
                                            {
                                                v["enabled"] = json!(!enabled)
                                            } else {
                                                agents.push(
                                                    json!({"id":id,"enabled":!enabled,"env":[]}),
                                                );
                                            }
                                            s.patch(json!({"agents":agents}), cx)
                                        },
                                    )),
                                ),
                        );
                    row = row.child(
                        div()
                            .mt_2()
                            .text_size(px(11.))
                            .text_color(self.theme.subtle)
                            .child(format!(
                                "{} · {}",
                                if installed { "Installed" } else { "Not found" },
                                command
                            )),
                    );
                    if let Some(hint) = &a.install_hint {
                        let h = hint.clone();
                        row=row.child(self.button(format!("install-hint-{}",a.id),"Copy installation command").on_click(cx.listener(move|s,_,_,cx|{cx.write_to_clipboard(ClipboardItem::new_string(h.clone()));s.notice=Some("Installation command copied. Run it in Terminal, then choose Check again.".into());cx.notify()})));
                    }
                    content = content.child(row);
                }
                let enabled = self.config["default"]["prompt_queue_enabled"]
                    .as_bool()
                    .unwrap_or(true);
                content = content.child(self.section("Prompt queue")).child(
                    self.button(
                        "queue-preference",
                        if enabled { "Enabled" } else { "Disabled" },
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.setting("default", "prompt_queue_enabled", json!(!enabled), cx)
                    })),
                );
            }
            "activity" => match self.store.as_ref().map(|s| s.activity_stats(None, None)) {
                Some(Ok(stats)) => {
                    let summary = &stats["summary"];
                    let mut row = div().flex().flex_wrap().gap_3();
                    for (label, field) in [
                        ("Total tasks", "total_tasks"),
                        ("Total turns", "total_turns"),
                        ("Tool calls", "total_tool_calls"),
                        ("Current streak", "current_streak_days"),
                        ("Longest streak", "longest_streak_days"),
                    ] {
                        row = row.child(
                            div()
                                .flex_1()
                                .min_w(px(120.))
                                .p_4()
                                .rounded_lg()
                                .bg(self.theme.panel)
                                .child(div().text_size(px(26.)).child(summary[field].to_string()))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(self.theme.subtle)
                                        .child(label),
                                ),
                        );
                    }
                    content = content.child(row).child(self.section("Harness activity"));
                    for harness in stats["harnesses"].as_array().into_iter().flatten() {
                        content = content.child(
                            div()
                                .p_3()
                                .rounded_lg()
                                .bg(self.theme.panel)
                                .child(
                                    harness["label"]
                                        .as_str()
                                        .or(harness["harness"].as_str())
                                        .unwrap_or("Agent")
                                        .to_string(),
                                )
                                .child(div().text_size(px(12.)).child(format!(
                                    "{} tasks · {} runs · {} tool calls",
                                    harness["tasks"], harness["runs"], harness["tool_calls"]
                                ))),
                        );
                    }
                }
                Some(Err(e)) => content = content.child(format!("Could not load activity: {e}")),
                None => content = content.child("Storage is unavailable."),
            },
            "archive" => {
                let rows = self
                    .store
                    .as_ref()
                    .and_then(|s| s.list_archived_sessions().ok())
                    .unwrap_or_default();
                if rows.is_empty() {
                    content = content.child("No archived chats.");
                }
                for row in rows {
                    let id = row.id.clone();
                    let del = row.id.clone();
                    content = content.child(
                        div()
                            .p_3()
                            .rounded_lg()
                            .bg(self.theme.panel)
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div().flex_1().child(row.title).child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(self.theme.subtle)
                                        .child(row.cwd),
                                ),
                            )
                            .child(self.button(format!("restore-{id}"), "Restore").on_click(
                                cx.listener(move |s, _, _, cx| {
                                    if let Some(store) = &s.store {
                                        if let Err(e) = store.unarchive_session(&id) {
                                            s.notice = Some(e.to_string())
                                        }
                                    }
                                    s.reset_archive_visibility();
                                    s.refresh();
                                    cx.notify()
                                }),
                            ))
                            .child(
                                self.button(format!("delete-{del}"), "Delete")
                                    .text_color(self.theme.danger)
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.popup = Some(Popup::ConfirmDelete(del.clone()));
                                        cx.notify()
                                    })),
                            ),
                    );
                }
            }
            "mcp-servers" => {
                content = content.child(self.button("edit-mcp", "Edit MCP servers").on_click(
                    cx.listener(|s, _, w, cx| {
                        s.show_form(
                            Popup::Mcp,
                            serde_json::to_string_pretty(&s.config["mcp_servers"])
                                .unwrap_or_default(),
                            w,
                            cx,
                        )
                    }),
                ));
                for (i, server) in self.config["mcp_servers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    content = content.child(
                        div()
                            .id(("mcp-row", i))
                            .p_4()
                            .rounded_lg()
                            .bg(self.theme.panel)
                            .child(server["name"].as_str().unwrap_or("MCP server").to_string())
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(self.theme.subtle)
                                    .child(format!(
                                        "{} · {}",
                                        server["type"].as_str().unwrap_or(""),
                                        server["command"]
                                            .as_str()
                                            .or(server["url"].as_str())
                                            .unwrap_or("")
                                    )),
                            ),
                    );
                }
            }
            "browser" => {
                content=content.child(self.unavailable("The native embedded browser and Chrome extension bridge have not been migrated. Browser settings remain preserved in the existing configuration; this build cannot operate browser sessions."));
            }
            "openma" => {
                content=content.child(self.unavailable("OpenMA sign-in, remote tenants, cloud task delivery and runner management have not been migrated in this build. Existing account files remain untouched."));
            }
            _ => {
                content=content.child(div().p_4().rounded_lg().bg(self.theme.panel).flex().flex_col().gap_3().child("Backchat 0.0.20 · Rust + GPUI").child("Native development build").child(div().text_size(px(12.)).child(self.root.display().to_string())).child(self.button("open-config-folder","Show data folder").on_click(cx.listener(|s,_,_,cx|cx.reveal_path(&s.root))))).child(self.unavailable("This migration build does not yet have full UI/UX and integration parity. See the delivered parity inventory for the complete outstanding acceptance cases."));
            }
        }
        div().flex_1().min_w_0().h_full().child(
            div()
                .id("settings-scroll")
                .size_full()
                .overflow_y_scroll()
                .child(content),
        )
    }
    fn unavailable(&self, text: &str) -> Div {
        div()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(self.theme.border)
            .text_size(px(13.))
            .text_color(self.theme.muted)
            .child(text.to_string())
    }
    fn render_popup(&self, cx: &Context<Self>) -> AnyElement {
        if let Some(menu) = self.render_composer_menus(cx) { return menu; }
        let Some(popup) = &self.popup else {
            return div().into_any_element();
        };
        if let Popup::Topbar(id) = popup { return self.render_topbar_menu(id,cx); }
        if matches!(popup,Popup::Rename(_)) { return self.render_rename_dialog(cx); }
        if matches!(popup, Popup::Search) {
            return self.render_search(cx);
        }
        let menu = matches!(
            popup,
            Popup::RuntimeLocations
                | Popup::Run
                | Popup::Agents
                | Popup::Config(_)
                | Popup::Permissions
                | Popup::Projects
                | Popup::SidePanel
                | Popup::Session(_)
        );
        let menu_width = self.layout().composer.menu_width;
        let mut body = div()
            .w(px(if menu { menu_width } else { 540. }))
            .max_h(px(620.))
            .flex()
            .flex_col()
            .rounded_xl()
            .bg(self.theme.panel)
            .border_1()
            .border_color(self.theme.border)
            .shadow_lg()
            .p(px(if menu { 4. } else { 12. }))
            .gap_2()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let mut list = div()
            .id("popup-list")
            .overflow_y_scroll()
            .max_h(px(480.))
            .flex()
            .flex_col()
            .gap_1();
        let title = match popup {
            Popup::RuntimeLocations => "Run location",
            Popup::ThemeSelect(dark) => {
                if *dark {
                    "Dark theme"
                } else {
                    "Light theme"
                }
            }
            Popup::SidePanel => "Side panel",
            Popup::Run | Popup::Agents => "Run",
            Popup::Config(_) => "Configuration",
            Popup::Projects => "Project",
            Popup::Search => "Search",
            Popup::Session(_) | Popup::Topbar(_) => "Chat",
            Popup::Rename(_) => "Rename chat",
            Popup::ConfirmDelete(_) => "Delete chat?",
            Popup::Permissions => "Permissions",
            Popup::AddAgent => "Custom agent configuration",
            Popup::Mcp => "MCP server configuration",
            Popup::Raw(_) => "Event details",
        };
        if !menu {
            body = body.child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(title)
                    .child(
                        self.button("close-popup", "×")
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.popup = None;
                                cx.notify()
                            })),
                    ),
            );
        }
        match popup {
            Popup::RuntimeLocations => list = list.child(self.render_runtime_locations(cx)),
            Popup::ThemeSelect(dark) => {
                let dark = *dark;
                for theme in crate::theme::definitions()
                    .iter()
                    .filter(|d| d["appearance"] == if dark { "dark" } else { "light" })
                {
                    let id = theme["id"].as_str().unwrap().to_owned();
                    let selected = self.config["appearance"][if dark {
                        "dark_theme_id"
                    } else {
                        "light_theme_id"
                    }] == id;
                    list = list.child(
                        self.row(format!("theme-{id}"), "", selected)
                            .child(self.theme_glyph(Theme::named(&id)))
                            .child(theme["name"].as_str().unwrap().to_owned())
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.setting(
                                    "appearance",
                                    if dark {
                                        "dark_theme_id"
                                    } else {
                                        "light_theme_id"
                                    },
                                    json!(id),
                                    cx,
                                );
                                s.popup = None;
                                cx.notify()
                            })),
                    );
                }
            }
            Popup::SidePanel => {
                list = list
                    .child(
                        self.row(
                            "sidepanel-side-chat",
                            self.tr("New side chat", "新建侧边对话"),
                            false,
                        )
                        .on_click(cx.listener(|s, _, w, cx| {
                            s.open_side_chat(w, cx);
                            s.popup = None;
                        })),
                    )
                    .child(
                        self.row(
                            "sidepanel-side-launcher",
                            self.tr("Side chats", "侧边对话"),
                            false,
                        )
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.show_side_launcher(cx);
                            s.popup = None;
                        })),
                    )
                    .child(
                        self.row("sidepanel-files", self.tr("Files", "文件"), self.right)
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.open_side_tool("file", s.cwd.display().to_string(), "Files", cx);
                                s.popup = None;
                                cx.notify()
                            })),
                    )
                    .child(
                        self.row(
                            "sidepanel-browser",
                            self.tr("Browser", "浏览器"),
                            self.browser_panel.visible,
                        )
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.open_browser_url("about:blank", cx);
                            s.popup = None;
                            cx.notify()
                        })),
                    );
            }
            Popup::Run => {
                let agent = self.agents.iter().find(|a| a.id == self.selected_agent);
                list = list.child(
                    self.row("run-harness", "", false)
                        .h(px(40.))
                        .child(icon("bot.svg", 14.).text_color(self.theme.subtle))
                        .child(self.tr("Harness", "智能体"))
                        .child(div().flex_1())
                        .child(
                            div()
                                .text_color(self.theme.subtle)
                                .child(agent.map(|a| a.label.clone()).unwrap_or_default()),
                        )
                        .child(icon("chevron-right.svg", 14.).text_color(self.theme.subtle))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.popup = Some(Popup::Agents);
                            cx.notify()
                        })),
                );
                for option in crate::composer_logic::run_options(&self.composer_options()) {
                    let id = option["id"].as_str().unwrap_or("").to_string();
                    list = list.child(
                        self.row(format!("run-config-{id}"), "", false)
                            .h(px(40.))
                            .child(option["name"].as_str().unwrap_or("").to_string())
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_color(self.theme.subtle)
                                    .child(config_label(&option)),
                            )
                            .child(icon("chevron-right.svg", 14.).text_color(self.theme.subtle))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.popup = Some(Popup::Config(id.clone()));
                                cx.notify()
                            })),
                    );
                }
                if self.active.starts_with("draft") {
                    list = list.child(
                        self.row(
                            "reset-run-default",
                            self.tr("Reset to default", "恢复默认"),
                            false,
                        )
                        .h(px(40.))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.composer_state.overrides.remove(&s.active);
                            s.composer_state.recent["configByAgent"][&s.selected_agent] =
                                Value::Null;
                            s.popup = None;
                            cx.notify()
                        })),
                    );
                }
            }
            Popup::Agents => {
                for agent in self.agents.iter().filter(|a| a.enabled) {
                    let id = agent.id.clone();
                    let installed = agent.installed;
                    let label = format!(
                        "{}  {}{}",
                        if self.selected_agent == agent.id {
                            "✓"
                        } else {
                            " "
                        },
                        agent.label,
                        if installed { "" } else { " · Not installed" }
                    );
                    list = list.child(self.row(format!("pick-agent-{id}"), label, false).on_click(
                        cx.listener(move |s, _, _, cx| {
                            if installed {
                                if s.chats.get(&s.active).is_some_and(|c| c.ready) {
                                    s.notice = Some("Start a new chat to change its agent.".into());
                                } else {
                                    s.selected_agent = id.clone();
                                    s.popup = None;
                                }
                            } else {
                                s.previous_page = s.page.clone();
                                s.page = Page::Settings("agents".into());
                                s.popup = None;
                            }
                            cx.notify()
                        }),
                    ));
                }
            }
            Popup::Config(id) => {
                if let Some(option) = self
                    .composer_options()
                    .into_iter()
                    .find(|o| o["id"] == id.as_str())
                {
                    let mut options = vec![];
                    for v in option["options"].as_array().into_iter().flatten() {
                        if let Some(group) = v["options"].as_array() {
                            list = list.child(self.section(v["name"].as_str().unwrap_or("")));
                            options.extend(group.iter().cloned());
                        } else {
                            options.push(v.clone());
                        }
                    }
                    if option["type"] == "boolean" {
                        options = vec![
                            json!({"name":"Enabled","value":true}),
                            json!({"name":"Disabled","value":false}),
                        ];
                    }
                    for (i, v) in options.into_iter().enumerate() {
                        let config_id = id.clone();
                        let value = v["value"].clone();
                        list = list.child(
                            self.row(format!("config-option-{i}"), "", false)
                                .h_auto()
                                .min_h(px(40.))
                                .py_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(v["name"].as_str().unwrap_or("Option").to_string())
                                        .when_some(
                                            crate::composer_logic::option_hint(&option, &v),
                                            |d, hint| {
                                                d.child(
                                                    div()
                                                        .text_size(px(11.))
                                                        .text_color(self.theme.subtle)
                                                        .child(hint),
                                                )
                                            },
                                        ),
                                )
                                .when(option["currentValue"] == value, |d| {
                                    d.child(icon("check.svg", 14.).text_color(self.theme.muted))
                                })
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.set_composer_config(config_id.clone(), value.clone(), cx);
                                    if crate::composer_logic::permission_option(
                                        &s.composer_options(),
                                    )
                                    .is_some_and(|o| o["id"] == config_id)
                                        && s.config["default"]["permission_mode"] != "ask"
                                    {
                                        s.setting("default", "permission_mode", json!("ask"), cx);
                                    }
                                    s.popup = None;
                                    cx.notify()
                                })),
                        );
                    }
                }
            }
            Popup::Projects => {
                list = list.child(
                    self.row("choose-workspace", "Choose folder…", false)
                        .on_click(cx.listener(|s, _, _, cx| s.choose_folder(false, cx))),
                );
                for p in &self.projects {
                    let id = p.id.clone();
                    let path = PathBuf::from(&p.primary_folder);
                    list=list.child(self.row(format!("choose-project-{id}"),p.name.clone(),self.project.as_deref()==Some(&id)).on_click(cx.listener(move|s,_,_,cx|{if s.chats.get(&s.active).is_some_and(|c|c.ready){s.notice=Some("The running session retains its workspace. Create a new chat to change it.".into());}else{s.cwd=path.clone();s.project=Some(id.clone());}s.popup=None;cx.notify()})));
                }
            }
            Popup::Search => {
                body = body.child(self.search.clone());
                let query = self.search.read(cx).text();
                if query.trim().len() >= 2 {
                    if let Some(store) = &self.store {
                        match store.search_messages(&query, 12) {
                            Ok(hits) => {
                                for (i, h) in hits.into_iter().enumerate() {
                                    let id = h.session_id.clone();
                                    list = list.child(
                                        self.row(format!("hit-{i}"), h.session_title, false)
                                            .h_auto()
                                            .py_2()
                                            .flex_col()
                                            .items_start()
                                            .child(
                                                div()
                                                    .text_size(px(11.))
                                                    .text_color(self.theme.subtle)
                                                    .child(
                                                        h.snippet
                                                            .replace(['\u{2068}', '\u{2069}'], ""),
                                                    ),
                                            )
                                            .on_click(cx.listener(move |s, _, w, cx| {
                                                s.open_session(id.clone(), w, cx)
                                            })),
                                    );
                                }
                            }
                            Err(e) => list = list.child(e.to_string()),
                        }
                    }
                } else {
                    for session in self.sessions.iter().take(10) {
                        let id = session.id.clone();
                        list = list.child(
                            self.row(format!("recent-{id}"), session.title.clone(), false)
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    s.open_session(id.clone(), w, cx)
                                })),
                        );
                    }
                }
                list = list.child(self.render_openma_search(&query, cx));
            }
            Popup::Topbar(_) => unreachable!("rendered separately"),
            Popup::Session(id) => {
                if let Some(menu) = self
                    .pair_menu(id, cx)
                    .or_else(|| self.openma_session_menu(id, cx))
                {
                    list = list.child(menu);
                } else {
                    let name = self
                        .sessions
                        .iter()
                        .find(|s| &s.id == id)
                        .map(|s| s.title.clone())
                        .unwrap_or_default();
                    let rename = id.clone();
                    list = list.child(self.row("rename-session", "Rename", false).on_click(
                        cx.listener(move |s, _, w, cx| {
                            s.show_form(Popup::Rename(rename.clone()), name.clone(), w, cx)
                        }),
                    ));
                    let pin = id.clone();
                    let pinned = self
                        .sessions
                        .iter()
                        .find(|s| &s.id == id)
                        .is_some_and(|s| s.pinned_at.is_some());
                    list = list.child(
                        self.row("pin-session", if pinned { "Unpin" } else { "Pin" }, false)
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if let Some(store) = &s.store {
                                    let result = if pinned {
                                        store.unpin_session(&pin)
                                    } else {
                                        store.pin_session(&pin, None)
                                    };
                                    if let Err(e) = result {
                                        s.notice = Some(e.to_string())
                                    }
                                }
                                s.refresh();
                                s.popup = None;
                                cx.notify()
                            })),
                    );
                    let archive = id.clone();
                    list = list.child(self.row("archive-session", "Archive", false).on_click(
                        cx.listener(move |s, _, w, cx| {
                            s.request_archive_sessions(vec![archive.clone()],false,w,cx);
                        }),
                    ));
                    if id == &self.active {
                        list = list.child(
                            self.row(
                                "fork-session",
                                self.tr("Continue in new chat", "在新对话中继续"),
                                false,
                            )
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.fork_session(w, cx);
                                s.popup = None;
                            })),
                        );
                    }
                    let copy = id.clone();
                    list = list.child(self.row("copy-session", "Copy…", false).on_click(
                        cx.listener(move |s, _, _, cx| {
                            s.popup = None;
                            s.sidebar_state.dialog =
                                Some(sidebar_state::SectionDialog::Copy(copy.clone()));
                            cx.notify()
                        }),
                    ));
                    if !self.sidebar_state.custom.is_empty() {
                        let move_id = id.clone();
                        list = list.child(
                            self.row("move-to-section", "Move to section…", false)
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.popup = None;
                                    s.sidebar_state.dialog =
                                        Some(sidebar_state::SectionDialog::Move(move_id.clone()));
                                    cx.notify()
                                })),
                        );
                    }
                }
            }
            Popup::Rename(_) | Popup::AddAgent | Popup::Mcp => {
                body = body.child(self.form.clone());
                list = list.child(
                    self.button("save-form", "Save")
                        .bg(self.theme.bubble)
                        .on_click(cx.listener(|s, _, w, cx| s.submit_form(w, cx))),
                );
            }
            Popup::ConfirmDelete(id) => {
                let id = id.clone();
                list=list.child("This permanently removes the saved chat and transcript files. This cannot be undone.").child(self.button("confirm-delete","Delete permanently").text_color(self.theme.danger).on_click(cx.listener(move|s,_,w,cx|{if let Some(store)=&s.store{if let Err(e)=store.delete_session(&id){s.notice=Some(e.to_string());cx.notify();return}}s.scheduler.cleanup(&id);s.command(Command::Close{local_id:id.clone()});s.chats.remove(&id);s.refresh();if s.active==id{s.new_chat(w,cx)}s.popup=None;cx.notify()})));
            }
            Popup::Permissions => {
                for (value, en, zh, hint) in [
                    (
                        "auto",
                        "Full access",
                        "完全访问",
                        "Auto-approve every tool. Use with trusted agents.",
                    ),
                    (
                        "ask",
                        "Ask each time",
                        "每次询问",
                        "Show a modal for every tool call.",
                    ),
                    (
                        "read_only",
                        "Read-only",
                        "只读",
                        "Auto-reject anything that writes.",
                    ),
                ] {
                    list = list.child(
                        self.row(format!("permission-policy-{value}"), "", false)
                            .h_auto()
                            .min_h(px(48.))
                            .py_2()
                            .child(
                                div().flex_1().child(self.tr(en, zh)).child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(self.theme.subtle)
                                        .child(hint),
                                ),
                            )
                            .when(self.config["default"]["permission_mode"] == value, |d| {
                                d.child(icon("check.svg", 14.).text_color(self.theme.subtle))
                            })
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.setting("default", "permission_mode", json!(value), cx);
                                s.popup = None;
                                cx.notify()
                            })),
                    );
                }
            }
            Popup::Raw(value) => {
                list = list.child(
                    div()
                        .text_size(px(11.))
                        .font_family("Menlo")
                        .child(serde_json::to_string_pretty(value).unwrap_or_default()),
                );
            }
        }
        body = body.child(list);
        if menu {
            let anchor = self.menu_anchor.unwrap_or(point(
                px(self.viewport_width - self.layout().shell.stage_inset - 32.),
                px(self.viewport_height - 70.),
            ));
            let right = matches!(
                popup,
                Popup::Run | Popup::Agents | Popup::SidePanel | Popup::Session(_)
            );
            let x = (f32::from(anchor.x) - if right { menu_width - 14. } else { 14. })
                .clamp(8., (self.viewport_width - menu_width - 8.).max(8.));
            let upper = f32::from(anchor.y) > self.viewport_height / 2.;
            let body = body
                .absolute()
                .left(px(x))
                .when(upper, |d| {
                    d.bottom(px(
                        (self.viewport_height - f32::from(anchor.y) + 20.).max(8.)
                    ))
                })
                .when(!upper, |d| d.top(px(f32::from(anchor.y) + 20.)))
                .max_h(px((self.viewport_height - 100.).max(180.)));
            return div()
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, _, cx| {
                        s.popup = None;
                        cx.notify()
                    }),
                )
                .child(body)
                .into_any_element();
        }
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x00000035))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(90.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.popup = None;
                    cx.notify()
                }),
            )
            .child(body)
            .into_any_element()
    }
}
impl Render for Backchat {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.runtime_update_focus(w);
        self.sync_archive_dialog(w,cx);
        let route = match &self.page {
            Page::Chat if self.is_pair()=>"/pair/$pairId".to_string(),
            Page::Chat if self.active.starts_with("draft")=>"/".to_string(),
            Page::Chat=>"/chat/$sessionId".to_string(),
            Page::Projects if self.projects_ui.route.is_some()=>"/projects/$projectId".to_string(),
            Page::Projects=>"/projects".to_string(),
            Page::Scheduled=>"/scheduled".to_string(),
            Page::Settings(key) if key.starts_with("project:")=>"/settings/projects/$projectId".to_string(),
            Page::Settings(key)=>format!("/settings/{key}"),
        };
        crate::frame_observation::route(w,Some(&route));
        self.sidebar_state.keyboard_focus=self.accessibility.focused_control_key(w);
        self.accessibility.begin_frame(w, cx);
        self.begin_stream_frame(w, cx);
        if self.sidebar_state.return_focus {
            self.sidebar_state.return_focus = false;
            w.focus(&self.focus);
        }
        self.focus_browser_dialog(w, cx);
        if self.input.read(cx).focus.is_focused(w) {
            self.transcript_ui.selection.borrow_mut().clear();
        }
        if self.transcript_ui.selection_session != self.active {
            self.transcript_ui.selection_session = self.active.clone();
            self.transcript_ui.selection.borrow_mut().clear();
            self.transcript_ui.selection.borrow_mut().markers.clear();
        }
        let mut annotation_ids = self
            .prompt_annotations(&self.active)
            .iter()
            .filter_map(|a| a["id"].as_str().map(str::to_owned))
            .collect::<HashSet<_>>();
        if let Some(owner) = self.visible_side_annotation_owner() {
            annotation_ids.extend(
                self.prompt_annotations(&owner)
                    .iter()
                    .filter_map(|a| a["id"].as_str().map(str::to_owned)),
            );
        }
        self.transcript_ui
            .selection
            .borrow_mut()
            .markers
            .retain(|id, _| annotation_ids.contains(id));
        self.transcript_ui.selection.borrow_mut().begin_frame();
        self.viewport_width = f32::from(w.viewport_size().width);
        self.viewport_height = f32::from(w.viewport_size().height);
        self.sync_composer_menus(w, cx);
        self.mcp_apps.viewport = (self.viewport_width, self.viewport_height);
        let l = self.layout();
        crate::native_chrome::sync(w, l);
        let placeholder = if let Some(placeholder) = self.pair_placeholder() {
            placeholder
        } else if self.active.starts_with("draft") {
            home::theme_text(
                &self.theme.definition()["presentation"]["homeComposer"]["placeholder"],
                if self.zh() { "zh-CN" } else { "en" },
            )
            .unwrap_or(self.tr("Ask anything…", "有什么想聊的？"))
            .to_string()
        } else {
            self.tr("Reply…", "回复…").to_string()
        };
        let (auth_disabled, auth_placeholder, _) = if self.is_pair() || self.is_openma() || self.page!=Page::Chat {
            (false,None,None)
        } else { self.composer_auth_input_presentation() };
        let placeholder = if self.composer_state.skills.contains_key(&self.active) {
            self.translated("chat.addInstructions")
        } else {auth_placeholder.unwrap_or(placeholder)};
        if self.input.read(cx).placeholder.as_ref()!=placeholder || self.input.read(cx).disabled!=auth_disabled {
            self.input.update(cx, |i, _| { i.placeholder=placeholder.into(); i.disabled=auth_disabled; });
        }
        self.ensure_agent_setup(cx);
        if self.page != Page::Chat && !self.history_ui.active.is_empty() {
            self.history_leave();
        } else if self.page == Page::Chat && !self.active.starts_with("draft")
            && !self.is_pair() && self.history_ui.active != self.active {
            let id = self.active.clone();
            self.history_enter(&id);
        }
        let location = (self.page.clone(), self.active.clone());
        if self.nav_history.get(self.nav_index) != Some(&location) {
            self.nav_history.truncate(self.nav_index + 1);
            self.nav_history.push(location);
            self.nav_index = self.nav_history.len() - 1;
        }
        let dark = matches!(
            w.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        if dark != self.system_dark {
            self.system_dark = dark;
            if self.config["appearance"]["theme"] == "system" {
                self.apply_theme(cx)
            }
        }
        let mut root = div()
            .key_context("Backchat")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(self.theme.bg)
            .text_color(self.theme.fg)
            .font_family(".AppleSystemUIFont")
            .font_weight(FontWeight(l.type_scale.ui_weight))
            .text_size(px(l.type_scale.body))
            .line_height(px(l.type_scale.body_leading))
            .capture_any_mouse_down(|_, w, _| crate::accessibility::set_keyboard_focus_visible(false,w))
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if !e.keystroke.modifiers.platform && !e.keystroke.modifiers.alt && !e.keystroke.modifiers.control {
                    crate::accessibility::set_keyboard_focus_visible(true,w);
                }
                if s.runtime_toast_key(e,w,cx) { return; }
                s.browser_shortcut(e, w, cx);
            }))
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                s.response_selection_key(e, cx);
                if e.keystroke.key=="tab" && !e.keystroke.modifiers.platform && !e.keystroke.modifiers.control && !e.keystroke.modifiers.alt {
                    if e.keystroke.modifiers.shift { w.focus_prev(); } else { w.focus_next(); }
                    cx.stop_propagation();cx.notify();return;
                }
                if crate::accessibility::control_key(&e.keystroke, true, w, cx) { cx.stop_propagation(); }
            }))
            .capture_key_up(|e:&KeyUpEvent,w,_| crate::accessibility::prevent_duplicate_keyboard_click(&e.keystroke,w))
            .on_key_up(cx.listener(|_, e: &KeyUpEvent, w, cx| {
                if crate::accessibility::control_key(&e.keystroke, false, w, cx) { cx.stop_propagation(); }
            }))
            .on_action(
                cx.listener(|s, _: &crate::input::Paste, w, cx| s.paste_composer_image(w, cx)),
            )
            .on_action(cx.listener(|s, action: &crate::selection::OpenLinkContext, w, cx| s.open_markdown_link_context(action, w, cx)))
            .on_action(cx.listener(|s, _: &crate::Quit, w, cx| s.request_quit(w, cx)))
            .on_action(cx.listener(|s, _: &crate::ClosePopup, w, cx| {
                if s.collapse_runtime_toasts(w,cx) { return; }
                if s.sidebar_row_menu_open(){s.close_sidebar_row_menu(w,cx);return;}
                if s.archive_dialog_open() {s.cancel_archive_dialog(w,cx);return;}
                if s.close_topbar_menu(w,cx) { return; }
                if matches!(s.popup,Some(Popup::Rename(_))) {s.close_rename(w,cx);return;}
                if s.has_agent_auth_dialog() { s.close_composer_auth(w, cx); return; }
                if s.close_attachment_viewer(w, cx) {
                    return;
                }
                if s.sidebar_state.peek {
                    s.sidebar_state.peek = false;
                    s.sidebar_state.peek_deadline = None;
                    cx.notify();
                    return;
                }
                if s.browser_escape(w, cx) {
                    return;
                }
                if s.mcp_apps_escape(cx) {
                    return;
                }
                if s.workspace_escape() {
                    cx.notify();
                    return;
                }
                if s.progress_escape() {
                    cx.notify();
                    return;
                }
                if s.response_selection_escape() {
                    cx.notify();
                    return;
                }
                let had_popup = s.popup.take().is_some();
                s.transcript_ui.editing = None;
                s.sidebar_state.dialog = None;
                if !had_popup && matches!(s.page, Page::Settings(_)) {
                    s.settings_back(cx);
                }
                cx.notify()
            }))
            .on_action(cx.listener(|s, _: &crate::NewChat, w, cx| s.new_chat(w, cx)))
            .on_action(
                cx.listener(|s, action: &crate::OpenLink, _, cx| s.open_link(&action.url, cx)),
            )
            .on_action(cx.listener(|s, _: &crate::Settings, w, cx| {
                s.previous_page = s.page.clone();
                s.page = Page::Settings("activity".into());
                w.focus(&s.focus);
                cx.notify()
            }))
            .on_action(cx.listener(|s, _: &crate::Search, w, cx| s.toggle_search(w, cx)))
            .on_action(cx.listener(|s, _: &crate::ZoomIn, w, cx| {
                s.zoom = [0.85_f32, 1., 1.15, 1.3, 1.5]
                    .into_iter()
                    .find(|v| *v > s.zoom + 0.01)
                    .unwrap_or(1.5);
                w.set_rem_size(px(16. * s.zoom));
                s.apply_theme(cx)
            }))
            .on_action(cx.listener(|s, _: &crate::ZoomOut, w, cx| {
                s.zoom = [1.5_f32, 1.3, 1.15, 1., 0.85]
                    .into_iter()
                    .find(|v| *v < s.zoom - 0.01)
                    .unwrap_or(0.85);
                w.set_rem_size(px(16. * s.zoom));
                s.apply_theme(cx)
            }))
            .on_action(cx.listener(|s, _: &crate::ActualSize, w, cx| {
                s.zoom = 1.;
                w.set_rem_size(px(16.));
                s.apply_theme(cx)
            }));
        root = root
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    if s.response_selection_escape() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                s.sidebar_pointer(e, cx);
                s.response_selection_move(e, cx);
                if let Some((start, height)) = s.terminal_panel.drag {
                    s.terminal_panel.height =
                        (height + start - f32::from(e.position.y)).clamp(80., 600.);
                    cx.notify()
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.sidebar_state.drag = None;
                    s.response_selection_finish(cx);
                    if s.terminal_panel.drag.take().is_some() {
                        s.terminal_panel.persist(&s.root);
                    }
                }),
            );
        if let Some(asset) = self.theme.asset("app-background") {
            root = root.child(
                home::picture(asset)
                    .absolute()
                    .inset_0()
                    .size_full()
                    .opacity(0.24),
            );
        }
        let mut layout = div().relative().size_full().flex();
        if self.sidebar {
            layout = layout.child(self.render_sidebar(cx));
        }
        let body = match &self.page {
            Page::Chat => self.render_chat(cx),
            Page::Settings(key) => self.render_settings(key, cx),
            Page::Projects => self.render_projects(cx),
            Page::Scheduled => self.render_schedules(cx),
        };
        let mut central = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .pr(px(l.shell.stage_inset))
            .pb(px(l.shell.stage_inset))
            .flex()
            .flex_col()
            .child(body);
        if self.terminal_panel.open {
            central = central.child(self.render_terminal(cx));
        }
        layout = layout.child(central);
        if let Some(side) = self
            .render_side_chats(cx)
            .filter(|_| self.page == Page::Chat)
        {
            layout = layout.child(side);
        } else if let Some(side) = self
            .render_mcp_apps_side(cx)
            .filter(|_| self.page == Page::Chat)
        {
            layout = layout.child(side);
        } else if self.browser_panel.visible && self.page == Page::Chat {
            layout = layout.child(self.render_browser_panel(cx));
        } else if self.right && self.page == Page::Chat {
            layout = layout.child(self.render_files(cx));
        }
        root = root.child(layout);
        if !self.sidebar && self.sidebar_state.peek {
            root = root.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .h_full()
                    .w(px(l.shell.sidebar_footprint))
                    .occlude()
                    .shadow_lg()
                    .child(self.render_sidebar(cx)),
            );
        }
        root = root
            .child(self.render_sidebar_resizer(cx))
            .child(self.render_window_chrome(cx))
            .child(self.render_conversation_timeline(cx));
        if let Some(notice) = &self.notice {
            root = root.child(
                div()
                    .absolute()
                    .top_4()
                    .right_4()
                    .max_w(px(480.))
                    .p_3()
                    .rounded_lg()
                    .bg(self.theme.panel)
                    .border_1()
                    .border_color(self.theme.border)
                    .shadow_lg()
                    .text_size(px(12.))
                    .child(notice.clone())
                    .child(
                        self.button("dismiss-notice", "Dismiss")
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.notice = None;
                                cx.notify()
                            })),
                    ),
            );
        }
        root = root
            .child(self.render_sidebar_dialog(cx))
            .child(self.render_project_overlay(cx))
            .child(self.render_browser_data_panel(cx))
            .child(self.render_resource_overlay(cx))
            .child(self.render_progress_overlay(cx))
            .child(self.render_response_selection(w, cx))
            .child(self.render_browser_annotation_editor(cx));
        if let Some(overlay) = self.render_workspace_overlay(cx) {
            root = root.child(overlay);
        }
        if self.popup.is_some() || self.has_agent_auth_dialog() {
            root = root.child(self.render_popup(cx));
        }
        root.children(self.render_sidebar_row_menu(w,cx)).children(self.render_archive_dialog(cx))
            .children(self.render_external_tooltip(w,cx))
            .children(self.render_runtime_update_toasts(cx))
            .children(self.render_agent_update_popover(cx))
            .child(self.render_mcp_apps_overlay(cx))
            .child(self.render_attachment_viewer(cx))
            .child(crate::accessibility::focus_overlay(self.theme,l))
    }
}
fn config_label(o: &Value) -> String {
    let value = &o["currentValue"];
    for v in o["options"].as_array().into_iter().flatten() {
        if v["value"] == *value {
            return v["name"].as_str().unwrap_or("").into();
        }
        for inner in v["options"].as_array().into_iter().flatten() {
            if inner["value"] == *value {
                return inner["name"].as_str().unwrap_or("").into();
            }
        }
    }
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| o["name"].as_str().unwrap_or("Configure").into())
}
fn tool_detail(v: &Value) -> String {
    if let Some(text) = v["content"].as_array() {
        let strings = text
            .iter()
            .filter_map(|c| c["text"].as_str().or(c["content"]["text"].as_str()))
            .collect::<Vec<_>>();
        if !strings.is_empty() {
            return strings.join("\n");
        }
    }
    serde_json::to_string_pretty(v).unwrap_or_default()
}
fn begin_turn(chat: &mut Chat, id: &str, text: &str, detail: Value) {
    chat.last_turn = id.into();
    if chat
        .messages
        .iter()
        .any(|m| m.kind == "user" && m.key == id)
    {
        return;
    }
    chat.turn_meta.entry(id.into()).or_insert_with(|| TurnMeta {
        started: transcript::now(),
        status: "pending".into(),
        ..Default::default()
    });
    chat.messages.push(Message {
        kind: "user".into(),
        text: text.into(),
        key: id.into(),
        detail,
    });
    let index = chat.messages.len();
    chat.messages.push(Message {
        kind: "projection".into(),
        key: id.into(),
        ..Default::default()
    });
    chat.projection_indices.insert(id.into(), index);
    chat.projectors.insert(id.into(), TurnProjector::new());
}
fn begin_control_turn(chat: &mut Chat, id: &str) {
    chat.last_turn = id.into();
    if chat.messages.iter().any(|m| m.key == id) {
        return;
    }
    chat.turn_meta.entry(id.into()).or_insert_with(|| TurnMeta {
        started: transcript::now(),
        status: "pending".into(),
        ..Default::default()
    });
    chat.messages.push(Message {
        kind: "control".into(),
        key: id.into(),
        ..Default::default()
    });
    let index = chat.messages.len();
    chat.messages.push(Message {
        kind: "projection".into(),
        key: id.into(),
        ..Default::default()
    });
    chat.projection_indices.insert(id.into(), index);
    chat.projectors.insert(id.into(), TurnProjector::new());
}
fn project(chat: &mut Chat, id: &str, event: Value) {
    if id.is_empty() {
        return;
    }
    if let Some(event_id) = event["event_id"].as_str().filter(|id| !id.is_empty()) {
        if !chat.canonical_ids.insert(event_id.to_owned()) {
            return;
        }
    }
    // Retain deltas since the loaded page for a later prepend. The canonical
    // event identity still owns deduplication when those rows reach disk.
    chat.before_history.push((id.into(), event.clone()));
    let index = if let Some(index) = chat.projection_indices.get(id) {
        *index
    } else {
        let index = chat.messages.len();
        chat.messages.push(Message {
            kind: "projection".into(),
            key: id.into(),
            ..Default::default()
        });
        chat.projection_indices.insert(id.into(), index);
        index
    };
    let projector = chat.projectors.entry(id.into()).or_default();
    projector.apply(event);
    chat.messages[index].detail = projector.snapshot();
}
fn apply_update(chat: &mut Chat, u: &Value) {
    if let Some(goal) = progress_ui::active_goal(&u["_meta"]) {
        chat.goal = goal;
    }
    match u["sessionUpdate"].as_str().unwrap_or("") {
        "config_option_update" => {
            if let Some(options) = u["configOptions"].as_array() {
                session_auth::config(chat, options);
                chat.config = options.clone();
            }
        }
        "available_commands_update" => {
            chat.commands = u["availableCommands"]
                .as_array()
                .cloned()
                .unwrap_or_default();
        }
        "usage_update" => chat.usage = u.clone(),
        _ => {}
    }
}
/// A runtime status entry is not proof that persisted messages were read.
/// Build durable history first, then merge only undelivered live events. Runtime
/// readiness, configuration, pending requests and unsent queue remain untouched.
fn hydrate_history(chat: &mut Chat, events: &[backchat_core::storage::PersistedEvent]) {
    if chat.history_loaded {
        return;
    }
    let mut durable = Chat::default();
    replay_history(&mut durable, events);
    let mut raw_counts = HashMap::<String, usize>::new();
    for (_, event) in std::mem::take(&mut durable.before_history) {
        if event["event_id"].as_str().is_none_or(str::is_empty) {
            *raw_counts.entry(event.to_string()).or_default() += 1;
        }
    }
    durable.history_loaded = true;
    for message in &chat.messages {
        match message.kind.as_str() {
            "user" => begin_turn(
                &mut durable,
                &message.key,
                &message.text,
                message.detail.clone(),
            ),
            "control" if !(message.key.starts_with("replay-") && message.key.ends_with("-head")
                && !durable.messages.iter().any(|m|m.key==message.key)) => begin_control_turn(&mut durable, &message.key),
            _ => {}
        }
    }
    for (turn, event) in std::mem::take(&mut chat.before_history) {
        if event["event_id"].as_str().is_none_or(str::is_empty) {
            if let Some(count) = raw_counts.get_mut(&event.to_string()) {
                if *count > 0 {
                    *count -= 1;
                    continue;
                }
            }
        }
        project(&mut durable, &turn, event);
    }
    for (id, meta) in std::mem::take(&mut chat.turn_meta) {
        durable.turn_meta.entry(id).and_modify(|saved| {
            if (meta.ended.is_some() && meta.ended >= saved.ended)
                || (saved.status == "pending" && meta.status != "pending") {
                let started = saved.started.min(meta.started);
                let mut thoughts = saved.thoughts.clone();
                thoughts.merge_tail(&meta.thoughts);
                *saved = meta.clone();
                saved.started = started;
                saved.thoughts = thoughts;
            }
        }).or_insert(meta);
    }
    session_auth::merge_history(chat, &durable.auth_state);
    chat.messages = durable.messages;
    chat.projectors = durable.projectors;
    chat.projection_indices = durable.projection_indices;
    chat.canonical_ids = durable.canonical_ids;
    chat.turn_meta = durable.turn_meta;
    chat.before_history = durable.before_history;
    if chat.last_turn.is_empty() {
        chat.last_turn = durable.last_turn;
    }
    if chat.goal.is_null() {
        chat.goal = durable.goal;
    }
    if chat.usage.is_null() {
        chat.usage = durable.usage;
    }
    if chat.config.is_empty() {
        chat.config = durable.config;
    }
    if chat.commands.is_empty() {
        chat.commands = durable.commands;
    }
    chat.history_loaded = true;
}
fn replay_history(chat: &mut Chat, events: &[backchat_core::storage::PersistedEvent]) {
    let values = events
        .iter()
        .map(|e| serde_json::from_str::<Value>(&e.data).unwrap_or(Value::Null))
        .collect::<Vec<_>>();
    let injected_ids=values.iter().filter(|v| v["type"]=="user.message" && v["data"]["input_kind"]=="steering" && v["data"]["outcome"]=="injected")
        .filter_map(|v|v["data"]["client_id"].as_str().or(v["turn_id"].as_str())).collect::<std::collections::HashSet<_>>();
    for (index, event) in events.iter().enumerate() {
        let mut data = values[index].clone();
        if event.r#type=="user_prompt" && data["client_id"].as_str().or(data["turn_id"].as_str()).is_some_and(|id|injected_ids.contains(id)) {continue}
        if chat.last_turn.is_empty() && (
            matches!(event.r#type.as_str(), "agent_message"|"agent_message_chunk"|"agent_thought"|"agent_thought_chunk"|"tool_call"|"tool_call_update")
            || (event.r#type=="openma_event" && data["type"].as_str().is_some_and(|t|t.starts_with("agent.")||t.starts_with("tool.")))) {
            let id=data["turn_id"].as_str().map(str::to_string)
                .unwrap_or_else(||format!("replay-{}-head",event.session_id));
            begin_control_turn(chat,&id);
            if let Some(meta)=chat.turn_meta.get_mut(&id) {meta.started=event.ts;}
        }
        if event.r#type == "user_prompt" && data["turn_id"].as_str().is_none() {
            let client = data["client_id"].as_str();
            let next = events
                .iter()
                .enumerate()
                .skip(index + 1)
                .take_while(|(_, e)| e.r#type != "user_prompt")
                .find_map(|(j, e)| {
                    let v = &values[j];
                    if e.r#type == "openma_event"
                        && v["type"] == "user.message"
                        && v["data"]["input_kind"] != "steering"
                        && (client.is_none()
                            || v["data"]["client_id"].as_str() == client
                            || v["turn_id"].as_str() == client)
                    {
                        v["turn_id"].as_str()
                    } else {
                        None
                    }
                });
            if let Some(id) = next.or(client) {
                data["turn_id"] = json!(id)
            } else {
                data["turn_id"] = json!(format!("legacy-{}", event.seq))
            }
        }
        replay_at(chat, &event.r#type, &data, event.ts);
    }
}
fn replay(chat: &mut Chat, kind: &str, v: &Value) { replay_at(chat, kind, v, transcript::now()); }
fn replay_at(chat: &mut Chat, kind: &str, v: &Value, at: i64) {
    if kind=="user_prompt" && v["delivery"]["outcome"]=="injected" {
        // Original older history can carry just the transport steering fact.
        // Materialize its canonical view without writing/migrating user data.
        let mut data=v.clone();data["input_kind"]=json!("steering");data["outcome"]=json!("injected");data["active_turn_id"]=v["delivery"]["active_turn_id"].clone();
        let canonical=json!({"schema":"oma.event.v1","type":"user.message","turn_id":v.get("client_id").or(v.get("turn_id")).cloned().unwrap_or(Value::Null),"occurred_at":chrono::DateTime::from_timestamp_millis(at).map(|t|t.to_rfc3339()),"data":data});
        replay_at(chat,"openma_event",&canonical,at);return;
    }
    transcript::update_meta(chat, kind, v, at);
    if kind == "turn_started"
        && v["turn_id"]
            .as_str()
            .is_some_and(|id| id.starts_with("control-"))
    {
        begin_control_turn(chat, v["turn_id"].as_str().unwrap());
    } else if kind == "user_prompt" {
        let id = v["turn_id"]
            .as_str()
            .or(v["client_id"].as_str())
            .map(String::from)
            .unwrap_or_else(|| format!("replay-{}", chat.messages.len()));
        begin_turn(chat, &id, v["text"].as_str().unwrap_or(""), v.clone());
    } else if kind == "openma_event" {
        if let Some(goal) = progress_ui::active_goal(&v["data"]["adapter_meta"]) {
            chat.goal = goal;
        }
        if let Some(raw) = v.pointer("/raw/payload") {
            apply_update(chat, raw.get("update").unwrap_or(raw));
        }
        if v["type"] == "user.message" && v["data"]["input_kind"] != "steering" {
            let id = v["turn_id"].as_str().unwrap_or("");
            if !chat.projectors.contains_key(id) {
                begin_turn(
                    chat,
                    id,
                    v["data"]["text"].as_str().unwrap_or(""),
                    v["data"].clone(),
                );
            }
        } else if v.get("work_item_id").is_none_or(Value::is_null) {
            let injected=v["type"]=="user.message" && v["data"]["input_kind"]=="steering" && v["data"]["outcome"]=="injected";
            let id=if injected {v["data"]["active_turn_id"].as_str().or(v["turn_id"].as_str())} else {v["turn_id"].as_str()}.unwrap_or(&chat.last_turn).to_owned();
            project(chat, &id, v.clone());
        }
    } else {
        let event = match kind {
            "agent_message" => json!({"type":"text","text":v["text"]}),
            "agent_thought" => json!({"type":"thought","text":v["text"]}),
            _ => v.clone(),
        };
        let id = chat.last_turn.clone();
        project(chat, &id, event);
        apply_update(chat, v.get("update").unwrap_or(v));
    }
}
fn attachment(path: &PathBuf) -> anyhow::Result<Value> {
    let data = backchat_core::local_files::attachment(path)?
        .ok_or_else(|| anyhow::anyhow!("File is unavailable"))?;
    Ok(attachment_block(&data, false))
}
fn attachment_block(data: &Value, image_capability: bool) -> Value {
    if image_capability && data["kind"] == "image" && data["data"].is_string() {
        json!({"type":"image","data":data["data"],"mimeType":data["mimeType"],"uri":data["uri"]})
    } else {
        json!({"type":"resource_link","uri":data["uri"],"name":data["name"],"mimeType":data["mimeType"],"size":data["size"]})
    }
}
#[cfg(test)]
mod replay_compat_tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn injected_input_replays_into_parent_with_own_identity_and_preserves_parent_clock() {
        use backchat_core::storage::PersistedEvent;
        let make=|id:&str,kind:&str,turn:&str,data:Value,at:i64| ("openma_event",json!({"schema":"oma.event.v1","event_id":id,"session_id":"session","type":kind,"turn_id":turn,"occurred_at":chrono::DateTime::from_timestamp_millis(at).unwrap().to_rfc3339(),"data":data}),at);
        for shape in ["original","checkpoint","legacy","both"] {
            let mut rows=vec![make("prompt","user.message","parent",json!({"text":"Original question","input_kind":"prompt"}),1000),make("thought","agent.thinking","parent",json!({"text":"Thinking before interruption"}),1500)];
            let metadata=json!({"text":"Injected 中文🙂","client_id":"steer","attachments":[{"path":"/tmp/steered.txt"}],"annotations":[{"id":"annotation"}],"delivery":{"outcome":"injected","active_turn_id":"parent"}});
            if matches!(shape,"legacy"|"both") {rows.push(("user_prompt",metadata.clone(),2500));}
            if shape!="legacy" {
                let mut data=metadata.clone();data["input_kind"]=json!("steering");data["outcome"]=json!("injected");data["active_turn_id"]=json!("parent");
                if shape=="original" || shape=="both" {data.as_object_mut().unwrap().remove("client_id");}
                rows.push(make("steering","user.message",if shape=="checkpoint" {"parent"}else{"steer"},data,2500));
            }
            rows.push(make("answer","agent.message_chunk","parent",json!({"text":"Continued answer","phase":"final_answer"}),3500));
            rows.push(make("done","turn.completed","parent",json!({"stop_reason":"end_turn"}),5000));
            let rows=rows.into_iter().enumerate().map(|(seq,(kind,v,at))|PersistedEvent{seq:seq as i64,session_id:"session".into(),r#type:kind.into(),data:v.to_string(),ts:at}).collect::<Vec<_>>();
            let mut chat=Chat::default();replay_history(&mut chat,&rows);
            assert_eq!(chat.messages.iter().filter(|m|m.kind=="user").count(),1,"{shape}");
            assert_eq!(chat.turn_meta.len(),1,"{shape}");assert_eq!(chat.turn_meta["parent"].started,1000,"{shape}");
            assert_eq!(chat.turn_meta["parent"].thoughts.seconds("",Some(5000)),1,"{shape}");
            assert_eq!(chat.projectors.len(),1,"{shape}");
            let projection=&chat.messages.iter().find(|m|m.kind=="projection").unwrap().detail;
            let inputs=projection["timeline"].as_array().unwrap().iter().filter(|v|v["kind"]=="user_input").collect::<Vec<_>>();
            assert_eq!(inputs.len(),1,"{shape}");assert_eq!(inputs[0]["clientId"],"steer","{shape}");
            assert_eq!(inputs[0]["text"],"Injected 中文🙂");assert_eq!(inputs[0]["attachments"],metadata["attachments"]);
            assert_eq!(projection["assistantText"],"Continued answer");
        }
    }
    fn hydration_rows() -> Vec<backchat_core::storage::PersistedEvent> {
        let canonical = |event_id: &str, kind: &str, data: Value| json!({"schema":"oma.event.v1","event_id":event_id,"type":kind,"session_id":"session","turn_id":"old","data":data});
        vec![
            (
                "user_prompt",
                json!({"client_id":"old","text":"saved question"}),
            ),
            (
                "openma_event",
                canonical("user", "user.message", json!({"text":"saved question"})),
            ),
            (
                "openma_event",
                canonical(
                    "first",
                    "agent.message_chunk",
                    json!({"text":"saved answer"}),
                ),
            ),
            (
                "openma_event",
                canonical("done", "turn.completed", json!({"stop_reason":"end_turn"})),
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (kind, data))| backchat_core::storage::PersistedEvent {
            seq: i as i64,
            session_id: "session".into(),
            r#type: kind.into(),
            data: data.to_string(),
            ts: 1000 + i as i64,
        })
        .collect()
    }
    #[::core::prelude::v1::test]
    fn snapshot_created_empty_chat_still_hydrates_persisted_conversation_once() {
        let rows = hydration_rows();
        let mut chat = Chat {
            ready: true,
            ..Default::default()
        };
        hydrate_history(&mut chat, &rows);
        hydrate_history(&mut chat, &rows);
        assert!(chat.history_loaded && chat.ready);
        assert_eq!(chat.messages.iter().filter(|m| m.kind == "user").count(), 1);
        assert_eq!(
            chat.messages
                .iter()
                .find(|m| m.kind == "projection")
                .unwrap()
                .detail["assistantText"],
            "saved answer"
        );
        assert_eq!(chat.turn_meta["old"].status, "complete");
    }
    #[::core::prelude::v1::test]
    fn prepending_a_partial_turn_preserves_live_text_and_durable_timestamps() {
        let mut rows=hydration_rows();let mut chat=Chat::default();
        let mut prompt:Value=serde_json::from_str(&rows[1].data).unwrap();
        prompt["data"]["input_kind"]=json!("prompt");rows[1].data=prompt.to_string();
        hydrate_history(&mut chat,&rows[2..]);
        assert_eq!(chat.turn_meta["old"].started,rows[2].ts);
        let live=json!({"schema":"oma.event.v1","event_id":"during-paging","type":"agent.message_chunk","turn_id":"old","data":{"text":" live during paging"}});
        project(&mut chat,"old",live.clone());
        chat.history_loaded=false;hydrate_history(&mut chat,&rows);
        assert_eq!(chat.turn_meta["old"].started,rows[1].ts);
        assert_eq!(chat.messages.iter().filter(|m|m.kind=="user").count(),1);
        assert_eq!(chat.messages.iter().filter(|m|m.kind=="control").count(),0);
        assert_eq!(chat.messages.iter().find(|m|m.kind=="projection").unwrap().detail["assistantText"],"saved answer live during paging");
        project(&mut chat,"old",live);
        assert_eq!(chat.messages.iter().find(|m|m.kind=="projection").unwrap().detail["assistantText"],"saved answer live during paging");
    }
    #[::core::prelude::v1::test]
    fn hydration_merges_live_canonical_events_and_queue_without_duplicate_or_reordering() {
        let rows = hydration_rows();
        let mut chat = Chat::default();
        begin_turn(
            &mut chat,
            "new",
            "queued question",
            json!({"attachments":[]}),
        );
        chat.ready = true;
        chat.running = true;
        chat.queued_ids = vec!["new".into()];
        chat.config = vec![json!({"id":"model","currentValue":"live"})];
        chat.requests
            .push((json!(7), "session/request_permission".into(), json!({})));
        let repeated: Value = serde_json::from_str(&rows[2].data).unwrap();
        project(&mut chat, "old", repeated.clone());
        let tail = json!({"schema":"oma.event.v1","event_id":"tail","type":"agent.message_chunk","turn_id":"old","data":{"text":" plus live tail"}});
        project(&mut chat, "old", tail.clone());
        hydrate_history(&mut chat, &rows);
        project(&mut chat, "old", repeated);
        project(&mut chat, "old", tail);
        hydrate_history(&mut chat, &rows);
        assert_eq!(
            chat.messages
                .iter()
                .filter(|m| m.kind == "user")
                .map(|m| m.key.as_str())
                .collect::<Vec<_>>(),
            vec!["old", "new"]
        );
        assert_eq!(
            chat.messages
                .iter()
                .find(|m| m.kind == "projection" && m.key == "old")
                .unwrap()
                .detail["assistantText"],
            "saved answer plus live tail"
        );
        assert!(chat.ready && chat.running);
        assert_eq!(chat.last_turn, "new");
        assert_eq!(chat.queued_ids, vec!["new"]);
        assert_eq!(chat.requests.len(), 1);
        assert_eq!(chat.config[0]["currentValue"], "live");
    }
    #[::core::prelude::v1::test]
    fn replay_live_race_deduplicates_identity_not_repeated_text() {
        let mut chat = Chat::default();
        let event = |id: &str, seq: u64| json!({"schema":"oma.event.v1","event_id":id,"seq":seq,"type":"agent.message_chunk","session_id":"s","turn_id":"t","data":{"text":"repeat"}});
        replay(
            &mut chat,
            "user_prompt",
            &json!({"turn_id":"t","text":"go"}),
        );
        replay(&mut chat, "openma_event", &event("chunk-1", 1));
        project(&mut chat, "t", event("chunk-1", 1));
        assert_eq!(
            chat.messages
                .iter()
                .find(|m| m.kind == "projection")
                .unwrap()
                .detail["assistantText"],
            "repeat"
        );
        project(&mut chat, "t", event("chunk-2", 2));
        assert_eq!(
            chat.messages
                .iter()
                .find(|m| m.kind == "projection")
                .unwrap()
                .detail["assistantText"],
            "repeatrepeat"
        );
        project(&mut chat, "t", event("chunk-2", 2));
        assert_eq!(
            chat.messages
                .iter()
                .find(|m| m.kind == "projection")
                .unwrap()
                .detail["assistantText"],
            "repeatrepeat"
        );
    }

    #[::core::prelude::v1::test]
    fn control_replay_keeps_output_without_inventing_a_user_prompt() {
        let mut chat = Chat::default();
        replay(
            &mut chat,
            "turn_started",
            &json!({"turn_id":"control-1","control":true}),
        );
        replay(
            &mut chat,
            "openma_event",
            &json!({"schema":"oma.event.v1","type":"agent.message_chunk","turn_id":"control-1","data":{"text":"Updated goal"}}),
        );
        replay(
            &mut chat,
            "openma_event",
            &json!({"schema":"oma.event.v1","type":"turn.completed","turn_id":"control-1","data":{"stop_reason":"end_turn"}}),
        );
        assert!(!chat.messages.iter().any(|m| m.kind == "user"));
        assert_eq!(
            chat.messages.iter().filter(|m| m.kind == "control").count(),
            1
        );
        assert_eq!(
            chat.messages
                .iter()
                .find(|m| m.kind == "projection")
                .unwrap()
                .detail["assistantText"],
            "Updated goal"
        );
        assert_eq!(chat.turn_meta["control-1"].status, "complete");
    }
    #[::core::prelude::v1::test]
    fn original_client_id_and_legacy_prompt_rows_pair_with_canonical_turn() {
        for client in [None, Some("client-1")] {
            let mut prompt = json!({"text":"original user text","attachments":[]});
            if let Some(client) = client {
                prompt["client_id"] = json!(client)
            }
            let canonical = |kind: &str, data: Value| json!({"schema":"oma.event.v1","type":kind,"event_id":kind,"session_id":"session","turn_id":"actual-turn","occurred_at":"2026-11-06T00:00:00Z","data":data});
            let rows = vec![
                ("user_prompt", prompt),
                (
                    "openma_event",
                    canonical(
                        "user.message",
                        json!({"text":"original user text","client_id":client}),
                    ),
                ),
                (
                    "openma_event",
                    canonical("agent.message_chunk", json!({"text":"one answer"})),
                ),
                (
                    "openma_event",
                    canonical("turn.completed", json!({"stop_reason":"end_turn"})),
                ),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (kind, data))| backchat_core::storage::PersistedEvent {
                seq: i as i64,
                session_id: "session".into(),
                r#type: kind.into(),
                data: data.to_string(),
                ts: 1000 + i as i64,
            })
            .collect::<Vec<_>>();
            let mut chat = Chat::default();
            replay_history(&mut chat, &rows);
            let users = chat
                .messages
                .iter()
                .filter(|m| m.kind == "user")
                .collect::<Vec<_>>();
            assert_eq!(users.len(), 1);
            assert_eq!(users[0].key, "actual-turn");
            assert_eq!(chat.turn_meta["actual-turn"].status, "complete");
            assert_eq!(chat.turn_meta["actual-turn"].ended, Some(1003));
            assert_eq!(
                chat.messages
                    .iter()
                    .find(|m| m.kind == "projection")
                    .unwrap()
                    .detail["assistantText"],
                "one answer"
            );
        }
    }
}
