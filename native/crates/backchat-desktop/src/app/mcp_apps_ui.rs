//! Original MCP Apps inline/fullscreen/PIP surfaces, backed by real sandboxed Chromium.
use super::*;
use crate::browser::{BrowserEvent, BrowserView};
use backchat_core::{
    browser::{BrowserService, BrowserTab},
    mcp_app_bridge::{self as bridge, Effect, PipRect},
    mcp_app_browser::{AppChannel, ResourceServer},
    mcp_apps::McpApps,
};
use std::{
    sync::{Arc, Mutex, mpsc},
    time::Instant,
};
struct Prepared {
    tab: BrowserTab,
    channel: AppChannel,
    _resources: Arc<ResourceServer>,
}
enum FrameAction {
    Changed,
    OpenLink(Value, String),
    Message(Value, String),
}
struct FrameNotice {
    key: String,
    action: FrameAction,
}
struct Record {
    generation: String,
    tool: Value,
    view: Option<Entity<McpFrame>>,
    error: Option<String>,
    dismissed: bool,
}
struct SharedApps {
    servers: Arc<Mutex<Vec<Value>>>,
    apps: Arc<McpApps>,
    executor: Arc<tokio::runtime::Runtime>,
    resources: Arc<tokio::sync::OnceCell<Arc<ResourceServer>>>,
}
pub(super) struct McpAppsState {
    _shared: Arc<SharedApps>,
    root: PathBuf,
    servers: Arc<Mutex<Vec<Value>>>,
    apps: Arc<McpApps>,
    executor: Arc<tokio::runtime::Runtime>,
    resources: Arc<tokio::sync::OnceCell<Arc<ResourceServer>>>,
    records: HashMap<String, Record>,
    tx: mpsc::Sender<(String, String, Result<Prepared, String>)>,
    rx: mpsc::Receiver<(String, String, Result<Prepared, String>)>,
    events_tx: mpsc::Sender<FrameNotice>,
    events_rx: mpsc::Receiver<FrameNotice>,
    active: String,
    pub viewport: (f32, f32),
    pip: HashMap<String, PipRect>,
    drag: Option<(String, String, Point<Pixels>, PipRect)>,
    selected_side: Option<String>,
}
impl McpAppsState {
    pub fn new(root: &std::path::Path, config: &Value) -> Self {
        static SHARED: std::sync::OnceLock<Mutex<HashMap<PathBuf, std::sync::Weak<SharedApps>>>> =
            std::sync::OnceLock::new();
        let key = root.canonicalize().unwrap_or_else(|_| root.to_owned());
        let mut instances = SHARED
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap();
        let shared = if let Some(shared) = instances.get(&key).and_then(std::sync::Weak::upgrade) {
            shared
        } else {
            let servers = Arc::new(Mutex::new(
                config["mcp_servers"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            ));
            let source = servers.clone();
            let apps = Arc::new(McpApps::new(Arc::new(move || {
                source.lock().unwrap().clone()
            })));
            let executor = Arc::new(
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("MCP Apps event loop"),
            );
            let shared = Arc::new(SharedApps {
                servers,
                apps,
                executor,
                resources: Arc::new(tokio::sync::OnceCell::new()),
            });
            instances.insert(key, Arc::downgrade(&shared));
            shared
        };
        let servers = shared.servers.clone();
        let apps = shared.apps.clone();
        let executor = shared.executor.clone();
        let resources = shared.resources.clone();
        let (tx, rx) = mpsc::channel();
        let (events_tx, events_rx) = mpsc::channel();
        Self {
            _shared: shared,
            root: root.into(),
            servers,
            apps,
            executor,
            resources,
            records: HashMap::new(),
            tx,
            rx,
            events_tx,
            events_rx,
            active: String::new(),
            viewport: (1200., 800.),
            pip: HashMap::new(),
            drag: None,
            selected_side: None,
        }
    }
    fn load(&self, key: String, generation: String, tool: Value, context: Value) {
        let apps = self.apps.clone();
        let resources = self.resources.clone();
        let root = self.root.join("mcp-apps/browser");
        let tx = self.tx.clone();
        self.executor.spawn(async move {
            let result = async {
                let input = bridge::resolve_input(&tool)
                    .ok_or_else(|| anyhow::anyhow!("This tool has no MCP App resource"))?;
                let resource = apps.resolve(&input).await?.ok_or_else(|| {
                    anyhow::anyhow!(
                        "The MCP App resource is unavailable from the configured servers"
                    )
                })?;
                let resources = resources
                    .get_or_try_init(|| async {
                        ResourceServer::start(apps.documents.clone())
                            .await
                            .map(Arc::new)
                    })
                    .await?
                    .clone();
                tokio::task::spawn_blocking(move || {
                    let browser = BrowserService::spawn(&root)?;
                    let mut tool = tool;
                    tool["__server_id"] = resource["server_id"].clone();
                    let (tab, channel) =
                        AppChannel::create(browser, &resources, &resource, context, tool)?;
                    Ok::<_, anyhow::Error>(Prepared {
                        tab,
                        channel,
                        _resources: resources,
                    })
                })
                .await?
            }
            .await
            .map_err(|e: anyhow::Error| format!("Could not open MCP App: {e:#}"));
            let _ = tx.send((key, generation, result));
        });
    }
}
struct McpFrame {
    key: String,
    view: Entity<BrowserView>,
    channel: AppChannel,
    apps: Arc<McpApps>,
    executor: Arc<tokio::runtime::Runtime>,
    _resources: Arc<ResourceServer>,
    events: mpsc::Sender<FrameNotice>,
    reply_tx: mpsc::Sender<(Value, Result<Value, String>)>,
    reply_rx: mpsc::Receiver<(Value, Result<Value, String>)>,
    theme: Theme,
    locale: String,
    pub mode: String,
    pub docked: bool,
    pub dismissed: bool,
    pub height: f32,
    pub error: Option<String>,
    dismiss_at: Option<Instant>,
    label: String,
}
impl McpFrame {
    fn new(
        key: String,
        prepared: Prepared,
        apps: Arc<McpApps>,
        executor: Arc<tokio::runtime::Runtime>,
        events: mpsc::Sender<FrameNotice>,
        theme: Theme,
        locale: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = cx.new(|cx| BrowserView::from_tab(prepared.tab, cx));
        cx.subscribe(&view, |s, _, BrowserEvent(event), cx| {
            s.browser_event(event, cx)
        })
        .detach();
        let (reply_tx, reply_rx) = mpsc::channel();
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(30))
                    .await;
                if weak.update(cx, |s, cx| s.poll(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let label = prepared.channel.bridge.tool["title"]
            .as_str()
            .unwrap_or("Interactive app")
            .to_string();
        Self {
            key,
            view,
            channel: prepared.channel,
            apps,
            executor,
            _resources: prepared._resources,
            events,
            reply_tx,
            reply_rx,
            theme,
            locale,
            mode: "inline".into(),
            docked: false,
            dismissed: false,
            height: 360.,
            error: None,
            dismiss_at: None,
            label,
        }
    }
    fn notice(&self, action: FrameAction) {
        let _ = self.events.send(FrameNotice {
            key: self.key.clone(),
            action,
        });
    }
    fn reply(&mut self, id: Value, result: Result<Value, String>) {
        let message = match result {
            Ok(v) => bridge::result(id, v),
            Err(e) => bridge::error(id, -32603, &e),
        };
        if let Err(e) = self.channel.send(message) {
            self.error = Some(e.to_string())
        }
    }
    fn browser_event(&mut self, event: &Value, cx: &mut Context<Self>) {
        let effects = self.channel.event(event);
        if let Err(e) = self.channel.send_effects(&effects) {
            self.error = Some(e.to_string())
        }
        for effect in effects {
            match effect {
                Effect::Server {
                    request,
                    method,
                    params,
                } => {
                    let apps = self.apps.clone();
                    let server = self.channel.bridge.tool["__server_id"].clone();
                    let tx = self.reply_tx.clone();
                    self.executor.spawn(async move {
                        let result = apps
                            .request(&json!({"server_id":server,"method":method,"params":params}))
                            .await
                            .map_err(|e| e.to_string());
                        let _ = tx.send((request, result));
                    });
                }
                Effect::OpenLink { request, url } => {
                    self.notice(FrameAction::OpenLink(request, url))
                }
                Effect::Message { request, text } => {
                    self.notice(FrameAction::Message(request, text))
                }
                Effect::Size(height) => {
                    self.height = height as f32;
                    self.notice(FrameAction::Changed)
                }
                Effect::Mode(mode) => self.set_mode(mode, cx),
                Effect::Dismiss => self.dismiss(cx),
                Effect::TeardownComplete => {
                    self.dismissed = true;
                    self.dismiss_at = None;
                    self.notice(FrameAction::Changed);
                }
                Effect::Log(_) | Effect::Send(_) => {}
            }
        }
        cx.notify();
    }
    fn poll(&mut self, cx: &mut Context<Self>) {
        while let Ok((id, result)) = self.reply_rx.try_recv() {
            self.reply(id, result);
            cx.notify();
        }
        if self.dismiss_at.is_some_and(|at| Instant::now() >= at) {
            self.dismissed = true;
            self.dismiss_at = None;
            self.notice(FrameAction::Changed);
            cx.notify();
        }
    }
    fn set_mode(&mut self, mode: String, cx: &mut Context<Self>) {
        self.mode = bridge::display(&mode, &self.mode, &self.channel.bridge.modes);
        self.docked = false;
        let mut context = self.channel.bridge.context.clone();
        context["displayMode"] = json!(self.mode);
        let _ = self.channel.update_context(context);
        self.notice(FrameAction::Changed);
        cx.notify();
    }
    fn dock(&mut self, cx: &mut Context<Self>) {
        if self.channel.bridge.modes.iter().any(|m| m == "fullscreen") {
            self.set_mode("fullscreen".into(), cx)
        } else {
            self.docked = !self.docked;
            self.notice(FrameAction::Changed);
            cx.notify();
        }
    }
    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.dismiss_at.is_some() || self.dismissed {
            return;
        }
        match self.channel.teardown() {
            Ok(true) => self.dismiss_at = Some(Instant::now() + Duration::from_millis(1500)),
            _ => {
                self.dismissed = true;
                self.notice(FrameAction::Changed)
            }
        }
        cx.notify();
    }
    fn context(&mut self, theme: Theme, locale: &str, dimensions: Value, cx: &mut Context<Self>) {
        self.theme = theme;
        self.locale = locale.into();
        let mut context = self.channel.bridge.context.clone();
        context["theme"] = json!(if theme.dark { "dark" } else { "light" });
        context["locale"] = json!(locale);
        context["displayMode"] = json!(self.mode);
        context["containerDimensions"] = dimensions;
        if let Err(e) = self.channel.update_context(context) {
            self.error = Some(e.to_string())
        }
        cx.notify();
    }
}
impl Render for McpFrame {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        if self.dismissed {
            return div();
        }
        let button = |id: &'static str, name: &'static str, active: bool| {
            div()
                .id(id)
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .when(active, |d| d.bg(t.bubble).text_color(t.fg))
                .hover(move |d| d.bg(crate::theme::alpha(t.bubble, 0.7)))
                .child(icon(name, 14.).text_color(t.muted))
        };
        let mut header = div()
            .h(px(36.))
            .flex_shrink_0()
            .px_3()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(11.))
            .text_color(t.muted)
            .child(
                icon(
                    if self.mode == "pip" {
                        "picture-in-picture.svg"
                    } else {
                        "chart.svg"
                    },
                    14.,
                )
                .text_color(t.muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(self.label.clone()),
            );
        if self.mode == "pip" {
            header = header
                .child(
                    button(
                        "mcp-dock",
                        if self.docked {
                            "picture-in-picture.svg"
                        } else {
                            "panel-right.svg"
                        },
                        false,
                    )
                    .on_click(cx.listener(|s, _, _, cx| s.dock(cx))),
                )
                .child(
                    button("mcp-dismiss", "x.svg", false)
                        .on_click(cx.listener(|s, _, _, cx| s.dismiss(cx))),
                );
        } else if self.channel.bridge.modes.len() > 1 {
            for mode in self.channel.bridge.modes.clone() {
                let name = match mode.as_str() {
                    "pip" => "picture-in-picture.svg",
                    "fullscreen" => "maximize.svg",
                    _ => "minimize.svg",
                };
                header = header.child(
                    div()
                        .id(SharedString::from(format!("mcp-mode-{mode}")))
                        .size(px(28.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .cursor_pointer()
                        .when(self.mode == mode, |d| d.bg(t.bubble))
                        .hover(move |d| d.bg(crate::theme::alpha(t.bubble, 0.7)))
                        .child(icon(name, 14.).text_color(t.muted))
                        .on_click(cx.listener(move |s, _, _, cx| s.set_mode(mode.clone(), cx))),
                );
            }
        }
        let body = if let Some(error) = &self.error {
            div()
                .min_h(px(64.))
                .p_3()
                .text_size(px(12.))
                .text_color(t.danger)
                .child(error.clone())
        } else {
            div()
                .when(self.mode == "inline", |d| d.h(px(self.height)))
                .when(self.mode != "inline", |d| d.flex_1().min_h_0())
                .child(self.view.clone())
        };
        div()
            .flex()
            .flex_col()
            .w_full()
            .when(self.mode != "inline", |d| d.h_full())
            .rounded_xl()
            .overflow_hidden()
            .bg(t.panel)
            .child(header)
            .child(body)
    }
}
impl Backchat {
    fn mcp_context(&self) -> Value {
        json!({"theme":if self.theme.dark{"dark"}else{"light"},"displayMode":"inline","availableDisplayModes":bridge::DISPLAY_MODES,"containerDimensions":{"maxHeight":720},"locale":if self.zh(){"zh-CN"}else{"en"},"timeZone":iana_time_zone::get_timezone().unwrap_or_else(|_|"UTC".into()),"platform":"desktop","userAgent":"Backchat/0.0.1"})
    }
    pub(super) fn poll_mcp_apps(&mut self, cx: &mut Context<Self>) {
        *self.mcp_apps.servers.lock().unwrap() = self.config["mcp_servers"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if self.mcp_apps.active != self.active {
            self.mcp_apps.records.clear();
            self.mcp_apps.selected_side = None;
            self.mcp_apps.active = self.active.clone();
        }
        let mut tools = vec![];
        if self.page == Page::Chat {
            if let Some(chat) = self.chats.get(&self.active) {
                for message in &chat.messages {
                    if message.kind == "tool" {
                        tools.push(message.detail.clone())
                    }
                    if message.kind == "projection" {
                        tools.extend(
                            message.detail["tools"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .cloned(),
                        );
                    }
                }
            }
            if let Some(snapshot) = self.openma.snapshots.get(&self.active) {
                for turn in snapshot["projection"]["turns"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    tools.extend(turn["tools"].as_array().into_iter().flatten().cloned());
                }
            }
        }
        for tool in tools {
            if bridge::tool_resource(&tool).is_none() {
                continue;
            }
            let id = tool["toolCallId"].as_str().unwrap_or("");
            let key = format!("{}:{id}", self.active);
            if self
                .mcp_apps
                .records
                .get(&key)
                .is_some_and(|r| bridge::resolve_input(&r.tool) != bridge::resolve_input(&tool))
            {
                self.mcp_apps.records.remove(&key);
            }
            if let Some(record) = self.mcp_apps.records.get_mut(&key) {
                if record.tool != tool {
                    record.tool = tool.clone();
                    if let Some(view) = &record.view {
                        view.update(cx, |v, cx| {
                            let mut tool = tool;
                            tool["__server_id"] = v.channel.bridge.tool["__server_id"].clone();
                            if let Err(e) = v.channel.update_tool(tool) {
                                v.error = Some(e.to_string())
                            }
                            cx.notify();
                        });
                    }
                }
            } else {
                let generation = Uuid::new_v4().to_string();
                self.mcp_apps.records.insert(
                    key.clone(),
                    Record {
                        generation: generation.clone(),
                        tool: tool.clone(),
                        view: None,
                        error: None,
                        dismissed: false,
                    },
                );
                self.mcp_apps
                    .load(key, generation, tool, self.mcp_context());
                cx.notify();
            }
        }
        while let Ok((key, generation, result)) = self.mcp_apps.rx.try_recv() {
            if !self
                .mcp_apps
                .records
                .get(&key)
                .is_some_and(|r| r.generation == generation)
            {
                continue;
            }
            match result {
                Ok(mut prepared) => {
                    let mut tool = self.mcp_apps.records[&key].tool.clone();
                    tool["__server_id"] = prepared.channel.bridge.tool["__server_id"].clone();
                    prepared.channel.bridge.tool = tool;
                    let apps = self.mcp_apps.apps.clone();
                    let executor = self.mcp_apps.executor.clone();
                    let events = self.mcp_apps.events_tx.clone();
                    let theme = self.theme;
                    let locale = if self.zh() { "zh-CN" } else { "en" }.to_string();
                    let view = cx.new(|cx| {
                        McpFrame::new(
                            key.clone(),
                            prepared,
                            apps,
                            executor,
                            events,
                            theme,
                            locale,
                            cx,
                        )
                    });
                    self.mcp_apps.records.get_mut(&key).unwrap().view = Some(view);
                }
                Err(e) => self.mcp_apps.records.get_mut(&key).unwrap().error = Some(e),
            }
            cx.notify();
        }
        while let Ok(event) = self.mcp_apps.events_rx.try_recv() {
            let Some(view) = self
                .mcp_apps
                .records
                .get(&event.key)
                .and_then(|r| r.view.clone())
            else {
                continue;
            };
            match event.action {
                FrameAction::Changed => {
                    let frame = view.read(cx);
                    if frame.dismissed {
                        if let Some(record) = self.mcp_apps.records.get_mut(&event.key) {
                            record.dismissed = true;
                            record.view = None;
                        }
                        cx.notify();
                        continue;
                    }
                    if frame.mode == "fullscreen" || frame.docked {
                        self.mcp_apps.selected_side = Some(event.key.clone());
                    }
                    if frame.mode == "pip" {
                        let size = self.mcp_apps.viewport;
                        self.mcp_apps
                            .pip
                            .entry(event.key)
                            .or_insert_with(|| bridge::initial(size.0 as f64, size.1 as f64));
                    }
                }
                FrameAction::OpenLink(request, url) => {
                    let remote = self.is_openma();
                    let blocked = remote
                        && url::Url::parse(&url).ok().is_some_and(|u| {
                            let host = u.host_str().unwrap_or("");
                            host == "localhost"
                                || host.ends_with(".localhost")
                                || host == "[::1]"
                                || host == "0.0.0.0"
                                || host.starts_with("127.")
                        });
                    if blocked {
                        self.notice=Some("This address belongs to the remote environment. Open its preview through OpenMA.".into());
                    } else if !remote
                        && self.config["browser"]["enabled"] != false
                        && self.config["browser"][if backchat_core::browser::is_local_url(&url) {
                            "local_link_target"
                        } else {
                            "web_link_target"
                        }] == "in_app"
                    {
                        self.open_browser_url(&url, cx)
                    } else {
                        cx.open_url(&url)
                    }
                    view.update(cx, |v, cx| {
                        v.reply(request, Ok(json!({})));
                        cx.notify();
                    });
                }
                FrameAction::Message(request, text) => {
                    let local_id = self.active.clone();
                    let turn_id = Uuid::new_v4().to_string();
                    let outcome = if self.is_openma() {
                        if let Some(tasks) = self.openma.tasks.clone() {
                            let tx = view.read(cx).reply_tx.clone();
                            self.mcp_apps.executor.spawn(async move {
                                let result = tasks
                                    .send(&local_id, &turn_id, &text)
                                    .await
                                    .map(|_| json!({}))
                                    .map_err(|e| e.to_string());
                                let _ = tx.send((request, result));
                            });
                            None
                        } else {
                            Some((request, Err("Remote task runtime is unavailable".into())))
                        }
                    } else {
                        let result = self
                            .queue_mcp_message(&local_id, &turn_id, &text)
                            .map(|_| json!({}));
                        Some((request, result))
                    };
                    if let Some((request, result)) = outcome {
                        view.update(cx, |v, cx| {
                            v.reply(request, result);
                            cx.notify();
                        });
                    }
                }
            }
            cx.notify();
        }
        let locale = if self.zh() { "zh-CN" } else { "en" };
        for (key, record) in &self.mcp_apps.records {
            if let Some(view) = &record.view {
                let frame = view.read(cx);
                let mode = frame.mode.clone();
                let dims = if mode == "fullscreen" || frame.docked {
                    json!({"height":(self.mcp_apps.viewport.1-76.).max(160.)})
                } else if mode == "pip" {
                    let rect = self.mcp_apps.pip.get(key).copied().unwrap_or_else(|| {
                        bridge::initial(
                            self.mcp_apps.viewport.0 as f64,
                            self.mcp_apps.viewport.1 as f64,
                        )
                    });
                    json!({"width":rect.width.round(),"height":(rect.height-36.).max(0.).round()})
                } else {
                    json!({"maxHeight":720})
                };
                if frame.theme.dark != self.theme.dark
                    || frame.locale != locale
                    || frame.channel.bridge.context["containerDimensions"] != dims
                {
                    view.update(cx, |v, cx| v.context(self.theme, locale, dims, cx));
                }
            }
        }
    }
    pub(super) fn render_mcp_app(&self, tool: &Value, _cx: &Context<Self>) -> Div {
        if bridge::tool_resource(tool).is_none() {
            return div();
        }
        let key = format!(
            "{}:{}",
            self.active,
            tool["toolCallId"].as_str().unwrap_or("")
        );
        let frame = div().mt_2();
        if let Some(record) = self.mcp_apps.records.get(&key) {
            if record.dismissed {
                return div();
            }
            if let Some(view) = &record.view {
                let state = view.read(_cx);
                return if state.mode == "inline" && !state.dismissed {
                    frame.child(view.clone())
                } else {
                    div()
                };
            }
            if let Some(error) = &record.error {
                return frame
                    .min_h(px(64.))
                    .p_3()
                    .rounded_lg()
                    .text_size(px(12.))
                    .text_color(self.theme.danger)
                    .child(error.clone());
            }
        }
        frame
            .h(px(112.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_xl()
            .bg(self.theme.panel)
            .text_size(px(12.))
            .text_color(self.theme.muted)
            .child(self.tr("Loading interactive app…", "正在加载交互应用…"))
    }
    pub(super) fn render_mcp_apps_side(&self, cx: &Context<Self>) -> Option<Div> {
        let key = self.mcp_apps.selected_side.as_ref()?;
        let view = self.mcp_apps.records.get(key)?.view.as_ref()?;
        let frame = view.read(cx);
        if frame.dismissed || !(frame.mode == "fullscreen" || frame.docked) {
            return None;
        }
        Some(
            div()
                .w(px(self.browser_panel.width))
                .flex_shrink_0()
                .h_full()
                .pt(px(self.layout().shell.resource_top))
                .pr(px(self.layout().shell.stage_inset))
                .pb(px(self.layout().shell.stage_inset))
                .child(view.clone()),
        )
    }
    pub(super) fn render_mcp_apps_overlay(&self, cx: &Context<Self>) -> Div {
        let mut overlay = div().absolute().inset_0();
        for (key, record) in &self.mcp_apps.records {
            let Some(view) = &record.view else { continue };
            let frame = view.read(cx);
            if frame.mode != "pip" || frame.docked || frame.dismissed {
                continue;
            }
            let rect = bridge::constrain(
                self.mcp_apps.pip.get(key).copied().unwrap_or_else(|| {
                    bridge::initial(
                        self.mcp_apps.viewport.0 as f64,
                        self.mcp_apps.viewport.1 as f64,
                    )
                }),
                self.mcp_apps.viewport.0 as f64,
                self.mcp_apps.viewport.1 as f64,
            );
            let mut shell = div()
                .id(SharedString::from(format!("mcp-pip-{key}")))
                .absolute()
                .left(px(rect.x as f32))
                .top(px(rect.y as f32))
                .w(px(rect.width as f32))
                .h(px(rect.height as f32))
                .rounded_xl()
                .shadow_lg()
                .child(view.clone());
            let move_key = key.clone();
            shell = shell.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .right(px(70.))
                    .h(px(36.))
                    .cursor_move()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            s.mcp_apps.drag =
                                Some((move_key.clone(), "move".into(), e.position, rect));
                            cx.notify()
                        }),
                    ),
            );
            for (edge, x, y, w, h) in [
                ("north", 12., 0., rect.width - 24., 8.),
                ("south", 12., rect.height - 8., rect.width - 24., 8.),
                ("west", 0., 12., 8., rect.height - 24.),
                ("east", rect.width - 8., 12., 8., rect.height - 24.),
                ("north-west", 0., 0., 12., 12.),
                ("north-east", rect.width - 12., 0., 12., 12.),
                ("south-west", 0., rect.height - 12., 12., 12.),
                ("south-east", rect.width - 12., rect.height - 12., 12., 12.),
            ] {
                let key = key.clone();
                shell = shell.child(
                    div()
                        .absolute()
                        .left(px(x as f32))
                        .top(px(y as f32))
                        .w(px(w as f32))
                        .h(px(h as f32))
                        .cursor_crosshair()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                s.mcp_apps.drag =
                                    Some((key.clone(), edge.into(), e.position, rect));
                                cx.notify()
                            }),
                        ),
                );
            }
            overlay = overlay.child(shell);
        }
        if !self
            .mcp_apps
            .records
            .values()
            .filter_map(|r| r.view.as_ref())
            .any(|v| {
                let f = v.read(cx);
                f.mode == "pip" && !f.docked && !f.dismissed
            })
        {
            return div();
        }
        overlay
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                let Some((key, edge, start, rect)) = s.mcp_apps.drag.clone() else {
                    return;
                };
                let size = s.mcp_apps.viewport;
                let dx = f32::from(e.position.x - start.x) as f64;
                let dy = f32::from(e.position.y - start.y) as f64;
                let next = if edge == "move" {
                    bridge::move_pip(rect, dx, dy, size.0 as f64, size.1 as f64)
                } else {
                    bridge::resize_pip(rect, &edge, dx, dy, size.0 as f64, size.1 as f64)
                };
                s.mcp_apps.pip.insert(key, next);
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.mcp_apps.drag = None;
                    cx.notify()
                }),
            )
    }
}
impl Backchat {
    pub(super) fn queue_mcp_message(
        &mut self,
        id: &str,
        turn: &str,
        text: &str,
    ) -> Result<(), String> {
        let row = self
            .sessions
            .iter()
            .find(|r| r.id == id)
            .cloned()
            .ok_or_else(|| "MCP App session is no longer available".to_string())?;
        let agent = self
            .agents
            .iter()
            .find(|a| a.id == row.agent_id && a.installed)
            .cloned()
            .ok_or_else(|| "The session's agent is unavailable".to_string())?;
        let runtime = self
            .runtime
            .as_ref()
            .ok_or_else(|| "Agent runtime is unavailable".to_string())?
            .sender();
        let prompt = vec![json!({"type":"text","text":text})];
        begin_turn(
            self.chats.entry(id.into()).or_default(),
            turn,
            text,
            json!({}),
        );
        self.persist(
            id,
            "user_prompt",
            json!({"text":text,"turn_id":turn,"attachments":[]}),
        );
        let chat = self.chats.get_mut(id).unwrap();
        if !chat.ready || chat.configuring {
            chat.queued.push((turn.into(), prompt));
            if !chat.starting && !chat.configuring {
                chat.starting = true;
                let native = (!row.acp_session_id.is_empty()).then_some(row.acp_session_id);
                let options = self.session_options(id, &agent.id);
                runtime
                    .send(Command::StartConfigured {
                        start: StartSession {
                            local_id: id.into(),
                            agent: AgentCommand {
                                program: agent.command,
                                args: agent.args,
                                env: agent.env.into_iter().collect(),
                            },
                            cwd: PathBuf::from(row.cwd),
                            acp_session_id: native,
                            mcp_servers: self.config["mcp_servers"]
                                .as_array()
                                .cloned()
                                .unwrap_or_default(),
                        },
                        options,
                    })
                    .map_err(|e| e.to_string())?;
            }
        } else {
            runtime
                .send(Command::Prompt {
                    local_id: id.into(),
                    turn_id: turn.into(),
                    prompt,
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    pub(super) fn mcp_apps_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let views: Vec<_> = self
            .mcp_apps
            .records
            .values()
            .filter_map(|r| r.view.clone())
            .filter(|v| {
                let s = v.read(cx);
                s.mode != "inline" && !s.dismissed
            })
            .collect();
        if views.is_empty() {
            return false;
        }
        for view in views {
            view.update(cx, |s, cx| {
                if s.mode == "pip" {
                    s.dock(cx)
                } else {
                    s.set_mode("inline".into(), cx)
                }
            });
        }
        cx.notify();
        true
    }
}
impl Backchat {
    pub(crate) fn mcp_apps_test_snapshot(&self, cx: &App) -> Value {
        json!({"active":self.active,"frames":self.mcp_apps.records.iter().map(|(key,row)|{let state=row.view.as_ref().map(|v|v.read(cx));json!({"key":key,"dismissed":row.dismissed,"error":row.error.as_ref().or_else(||state.and_then(|s|s.error.as_ref())),"initialized":state.is_some_and(|s|s.channel.bridge.initialized),"mode":state.map(|s|s.mode.clone()),"height":state.map(|s|s.height),"docked":state.is_some_and(|s|s.docked),"browser_tab":state.map(|s|s.view.read(cx).tab_id().to_string()),"label":state.map(|s|s.label.clone())})}).collect::<Vec<_>>()})
    }
}
