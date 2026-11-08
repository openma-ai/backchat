//! Source inline-visualization file directives, watched fragments and real sandboxed frames.
use super::*;
use crate::browser::{BrowserEvent, BrowserView};
use backchat_core::{
    browser::{BrowserService, BrowserTab},
    inline_visualization as vis,
    mcp_app_browser::ResourceServer,
    mcp_apps::Documents,
};
use std::{
    cell::RefCell,
    sync::{Arc, mpsc},
};
struct Prepared {
    tab: BrowserTab,
    channel: vis::browser::Channel,
    resources: Arc<ResourceServer>,
}
struct Loaded {
    theme: Value,
    watch: Option<vis::Watch>,
    result: Result<(String, Option<Prepared>), String>,
}
struct Record {
    session: String,
    cwd: PathBuf,
    file: String,
    theme: Value,
    generation: String,
    inflight: bool,
    again: bool,
    content: Option<String>,
    watch: Option<vis::Watch>,
    frame: Option<Entity<VisualizationFrame>>,
    error: Option<String>,
}
pub(super) struct InlineVisualizationsState {
    root: PathBuf,
    executor: Arc<tokio::runtime::Runtime>,
    documents: Arc<Documents>,
    resources: Arc<tokio::sync::OnceCell<Arc<ResourceServer>>>,
    records: RefCell<HashMap<String, Record>>,
    tx: mpsc::Sender<(String, String, Loaded)>,
    rx: mpsc::Receiver<(String, String, Loaded)>,
    events_tx: mpsc::Sender<(String, String)>,
    events_rx: mpsc::Receiver<(String, String)>,
    active: String,
}
impl InlineVisualizationsState {
    pub fn new(root: &std::path::Path) -> Self {
        let (tx, rx) = mpsc::channel();
        let (events_tx, events_rx) = mpsc::channel();
        Self {
            root: root.into(),
            executor: Arc::new(
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("Visualization executor"),
            ),
            documents: Arc::default(),
            resources: Arc::new(tokio::sync::OnceCell::new()),
            records: RefCell::default(),
            tx,
            rx,
            events_tx,
            events_rx,
            active: String::new(),
        }
    }
    fn load(&self, key: &str) {
        let mut records = self.records.borrow_mut();
        let Some(r) = records.get_mut(key) else {
            return;
        };
        if r.inflight {
            r.again = true;
            return;
        }
        r.inflight = true;
        r.generation = Uuid::new_v4().to_string();
        let generation = r.generation.clone();
        let cwd = r.cwd.clone();
        let file = r.file.clone();
        let theme = r.theme.clone();
        let previous = r.content.clone();
        let needs_watch = r.watch.is_none();
        let tx = self.tx.clone();
        let documents = self.documents.clone();
        let resources = self.resources.clone();
        let root = self.root.join("inline-visualizations/browser");
        let key = key.to_owned();
        self.executor.spawn(async move {
            let io = tokio::task::spawn_blocking(move || {
                let options = vis::Options::default();
                let watch = if needs_watch {
                    vis::watch(&cwd, &file, &options).ok()
                } else {
                    None
                };
                let content = vis::read(&cwd, &file, &options)
                    .map(|v| v["content"].as_str().unwrap_or("").to_owned());
                (content, watch)
            })
            .await;
            let (read, watch) = match io {
                Ok(v) => v,
                Err(e) => (Err(e.into()), None),
            };
            let result = async {
                let content = read?;
                if previous.as_ref() == Some(&content) {
                    return Ok((content, None));
                }
                let resources = resources
                    .get_or_try_init(|| async {
                        ResourceServer::start(documents.clone()).await.map(Arc::new)
                    })
                    .await?
                    .clone();
                let html = vis::document(&content, &theme);
                let prepared = tokio::task::spawn_blocking(move || {
                    let service = BrowserService::spawn(&root)?;
                    let (tab, channel) =
                        vis::browser::Channel::create(&service, &resources, &documents, &html)?;
                    Ok::<_, anyhow::Error>(Prepared {
                        tab,
                        channel,
                        resources,
                    })
                })
                .await??;
                Ok::<_, anyhow::Error>((content, Some(prepared)))
            }
            .await
            .map_err(|e| format!("Could not load visualization: {e:#}"));
            let _ = tx.send((
                key,
                generation,
                Loaded {
                    theme,
                    watch,
                    result,
                },
            ));
        });
    }
}

struct VisualizationFrame {
    view: Entity<BrowserView>,
    channel: vis::browser::Channel,
    _resources: Arc<ResourceServer>,
    height: f32,
    session: String,
    events: mpsc::Sender<(String, String)>,
}
impl VisualizationFrame {
    fn new(
        prepared: Prepared,
        session: String,
        events: mpsc::Sender<(String, String)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = cx.new(|cx| BrowserView::from_tab(prepared.tab, cx));
        cx.subscribe(&view, |s, _, BrowserEvent(e), cx| {
            if let Some(e) = s.channel.event(e) {
                if e["type"] == "resize" {
                    s.height = e["height"].as_f64().unwrap_or(1.) as f32;
                    cx.notify()
                } else if e["type"] == "follow-up" {
                    let _ = s
                        .events
                        .send((s.session.clone(), e["prompt"].as_str().unwrap_or("").into()));
                }
            }
        })
        .detach();
        Self {
            view,
            channel: prepared.channel,
            _resources: prepared.resources,
            height: 1.,
            session,
            events,
        }
    }
}
impl Render for VisualizationFrame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .h(px(self.height))
            .min_h(px(1.))
            .overflow_hidden()
            .child(self.view.clone())
    }
}
impl Backchat {
    fn visualization_theme(&self) -> Value {
        let mut tokens = json!({"font-size":format!("{}px",self.layout().type_scale.ui)});
        if let Some(source) = self.theme.definition()["tokens"].as_object() {
            for (k, v) in source {
                tokens[format!("--{k}")] = v.clone();
            }
        }
        vis::theme(&tokens)
    }
    pub(super) fn render_visualized_markdown(
        &self,
        session: &str,
        surface: &str,
        text: &str,
        scope: Option<&crate::selection::Scope>,
        cx: &Context<Self>,
    ) -> Div {
        self.render_visualized_markdown_styled(session,surface,text,scope,crate::markdown::MarkdownStyle::Assistant,cx)
    }
    pub(super) fn render_visualized_markdown_styled(&self,session:&str,surface:&str,text:&str,scope:Option<&crate::selection::Scope>,style:crate::markdown::MarkdownStyle,cx:&Context<Self>)->Div {
        let cwd = self
            .sessions
            .iter()
            .find(|s| s.id == session)
            .map(|s| PathBuf::from(&s.cwd))
            .unwrap_or_else(|| self.cwd.clone());
        let segments = vis::split(text);
        if segments.len() == 1 && segments[0]["kind"] == "markdown" {
            return crate::markdown::render_selectable_styled(text, self.theme, Some(&cwd), scope,style);
        }
        let theme = self.visualization_theme();
        let mut out = div().flex().flex_col().w_full();
        for (i, segment) in segments.iter().enumerate() {
            if segment["kind"] == "markdown" {
                let mut scope = scope.cloned();
                if let Some(scope) = &mut scope {
                    scope.surface = format!("{}-markdown-{i}", scope.surface)
                }
                out = out.child(crate::markdown::render_selectable_styled(
                    segment["text"].as_str().unwrap_or(""),
                    self.theme,
                    Some(&cwd),
                    scope.as_ref(),
                    style,
                ));
                continue;
            }
            let file = segment["file"].as_str().unwrap_or("");
            let key = format!("{session}:{surface}:{i}:{file}");
            let load = {
                let mut records = self.inline_visualizations.records.borrow_mut();
                if let Some(r) = records.get_mut(&key) {
                    if r.theme != theme {
                        r.theme = theme.clone();
                        r.content = None;
                        true
                    } else {
                        false
                    }
                } else {
                    records.insert(
                        key.clone(),
                        Record {
                            session: session.into(),
                            cwd: cwd.clone(),
                            file: file.into(),
                            theme: theme.clone(),
                            generation: String::new(),
                            inflight: false,
                            again: false,
                            content: None,
                            watch: None,
                            frame: None,
                            error: None,
                        },
                    );
                    true
                }
            };
            if load {
                self.inline_visualizations.load(&key)
            }
            let records = self.inline_visualizations.records.borrow();
            let r = &records[&key];
            let mut block = div().mt_2().w_full();
            if let Some(error) = &r.error {
                block = block
                    .min_h(px(64.))
                    .p_3()
                    .text_color(self.theme.danger)
                    .child(error.clone())
            } else if let Some(frame) = &r.frame {
                block = block.child(frame.clone())
            } else {
                block = block
                    .h(px(112.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .rounded_xl()
                    .bg(self.theme.panel)
                    .text_size(px(12.))
                    .text_color(self.theme.muted)
                    .child(self.tr("Loading visualization…", "正在加载可视化…"))
            }
            out = out.child(block);
        }
        let _ = cx;
        out
    }
    pub(super) fn poll_inline_visualizations(&mut self, cx: &mut Context<Self>) {
        if self.inline_visualizations.active != self.active {
            self.inline_visualizations.active = self.active.clone();
            let mut sessions = HashSet::from([self.active.clone()]);
            for tab in self.side_tabs_snapshot() {
                if matches!(tab["type"].as_str(), Some("chat" | "subagent")) {
                    if let Some(id) = tab["payload"].as_str() {
                        sessions.insert(id.into());
                    }
                }
            }
            self.inline_visualizations
                .records
                .borrow_mut()
                .retain(|_, r| sessions.contains(&r.session));
        }
        let reload = self
            .inline_visualizations
            .records
            .borrow_mut()
            .iter_mut()
            .filter_map(|(key, r)| {
                let changed = r
                    .watch
                    .as_ref()
                    .is_some_and(|w| w.events.try_iter().count() > 0);
                changed.then(|| key.clone())
            })
            .collect::<Vec<_>>();
        for key in reload {
            self.inline_visualizations.load(&key)
        }
        while let Ok((key, generation, loaded)) = self.inline_visualizations.rx.try_recv() {
            let mut records = self.inline_visualizations.records.borrow_mut();
            let Some(r) = records.get_mut(&key).filter(|r| r.generation == generation) else {
                continue;
            };
            r.inflight = false;
            if let Some(w) = loaded.watch {
                r.watch = Some(w)
            }
            if r.theme == loaded.theme {
                match loaded.result {
                    Ok((content, prepared)) => {
                        r.error = None;
                        r.content = Some(content);
                        if let Some(prepared) = prepared {
                            let events = self.inline_visualizations.events_tx.clone();
                            let session = r.session.clone();
                            r.frame =
                                Some(cx.new(|cx| {
                                    VisualizationFrame::new(prepared, session, events, cx)
                                }));
                        }
                    }
                    Err(e) => {
                        r.error = Some(e);
                        r.content = None;
                    }
                }
            } else {
                r.content = None;
                r.again = true
            }
            let again = std::mem::take(&mut r.again);
            drop(records);
            if again {
                self.inline_visualizations.load(&key)
            }
            cx.notify();
        }

        while let Ok((session, text)) = self.inline_visualizations.events_rx.try_recv() {
            if let Err(e) = self.queue_mcp_message(&session, &Uuid::new_v4().to_string(), &text) {
                self.notice = Some(e)
            }
            cx.notify();
        }
    }
    pub(crate) fn visualization_test_snapshot(&self, cx: &App) -> Value {
        json!(self.inline_visualizations.records.borrow().iter().map(|(key,r)|json!({"key":key,"file":r.file,"session":r.session,"loading":r.inflight,"error":r.error,"content":r.content,"height":r.frame.as_ref().map(|f|f.read(cx).height),"browserTabId":r.frame.as_ref().map(|f|f.read(cx).view.read(cx).tab_id().to_string())})).collect::<Vec<_>>())
    }
}
