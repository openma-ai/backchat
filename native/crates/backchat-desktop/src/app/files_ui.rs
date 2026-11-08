//! Source FileTree/FilePreviewPane native views; filesystem reads stay off the UI thread.
use super::*;
use backchat_core::local_files as fs;
use std::{
    path::Path,
    sync::{Arc, mpsc},
    time::Instant,
};
#[derive(Default)]
struct FileTab {
    root: PathBuf,
    selected: Option<PathBuf>,
    expanded: HashSet<PathBuf>,
    cache: HashMap<PathBuf, Vec<Value>>,
    pending: HashSet<PathBuf>,
    errors: HashMap<PathBuf, String>,
    source: bool,
    focus: Option<PathBuf>,
}
struct Loaded {
    content: Value,
    preview: Value,
    language: String,
}
enum Reply {
    Dir(String, PathBuf, Vec<Value>),
    File(PathBuf, Loaded),
    Environment(String, Value),
    Compare(Result<Value, String>),
}
pub(super) struct FilesUiState {
    root: PathBuf,
    tabs: HashMap<String, FileTab>,
    active: String,
    loaded: HashMap<PathBuf, Loaded>,
    loading: HashSet<PathBuf>,
    tx: mpsc::Sender<Reply>,
    rx: mpsc::Receiver<Reply>,
    pub overview: bool,
    processes: Vec<Value>,
    background_views: std::cell::RefCell<HashMap<String, backchat_core::background_process::View>>,
    process_poll_at: Option<Instant>,
    environment: Value,
    environment_task: String,
    environment_at: Option<Instant>,
    environment_loading: bool,
    comparison: Option<Value>,
    menu: Option<(PathBuf, bool, Point<Pixels>)>,
    open_menu: Option<(PathBuf, Point<Pixels>)>,
    review: Entity<TextInput>,
    adding: bool,
    manual: HashMap<String, Vec<String>>,
    executor: Arc<tokio::runtime::Runtime>,
    focus: FocusHandle,
}
impl FilesUiState {
    pub(super) fn new(root: &Path, cx: &mut Context<Backchat>) -> Self {
        let (tx, rx) = mpsc::channel();
        let manual = std::fs::read(root.join("backchat-related-reviews.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            root: root.into(),
            tabs: HashMap::new(),
            active: String::new(),
            loaded: HashMap::new(),
            loading: HashSet::new(),
            tx,
            rx,
            overview: false,
            processes: vec![],
            background_views: std::cell::RefCell::default(),
            process_poll_at: None,
            environment: Value::Null,
            environment_task: String::new(),
            environment_at: None,
            environment_loading: false,
            comparison: None,
            menu: None,
            open_menu: None,
            review: cx.new(|cx| TextInput::new("https://…/pull/123", false, cx)),
            adding: false,
            manual,
            executor: Arc::new(
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("File resource worker"),
            ),
            focus: cx.focus_handle(),
        }
    }
    fn directory(&mut self, id: &str, path: PathBuf) {
        let Some(t) = self.tabs.get_mut(id) else {
            return;
        };
        if !t.pending.insert(path.clone()) {
            return;
        }
        let tx = self.tx.clone();
        let id = id.to_owned();
        std::thread::spawn(move || {
            let rows = fs::list_dir(&path);
            let _ = tx.send(Reply::Dir(id, path, rows));
        });
    }
    fn file(&mut self, path: PathBuf) {
        if self.loaded.contains_key(&path) || !self.loading.insert(path.clone()) {
            return;
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let content = fs::read_content(&path)
                .unwrap_or_else(|e| json!({"kind":"error","message":e.to_string()}));
            let preview = fs::resolve_preview(&path).unwrap_or(Value::Null);
            let language = fs::language_for_path(&path.to_string_lossy());
            if content["kind"] == "text" {
                crate::syntax::prepare(content["content"].as_str().unwrap_or(""), &language);
            }
            let _ = tx.send(Reply::File(
                path,
                Loaded {
                    content,
                    preview,
                    language,
                },
            ));
        });
    }
}
impl Backchat {
    pub(super) fn select_file_tab(&mut self, id: &str, root: &Path, preview: Option<&Path>) {
        self.files_ui.active = id.into();
        let replace = self.files_ui.tabs.get(id).is_none_or(|t| t.root != root);
        if replace {
            let mut t = FileTab {
                root: root.into(),
                selected: preview.map(Path::to_owned),
                ..Default::default()
            };
            t.expanded = fs::ancestors_within(
                &root.to_string_lossy(),
                preview.map(|p| p.to_string_lossy()).as_deref(),
            )
            .into_iter()
            .map(PathBuf::from)
            .collect();
            self.files_ui.tabs.insert(id.into(), t);
        } else if let Some(t) = self.files_ui.tabs.get_mut(id) {
            t.selected = preview.map(Path::to_owned);
        }
        let dirs = self.files_ui.tabs[id]
            .expanded
            .iter()
            .cloned()
            .chain([root.to_owned()])
            .collect::<Vec<_>>();
        for p in dirs {
            if !self.files_ui.tabs[id].cache.contains_key(&p) {
                self.files_ui.directory(id, p)
            }
        }
        if let Some(p) = preview {
            self.files_ui.file(p.into());
        }
    }
    pub(super) fn load_files(&mut self, path: PathBuf) {
        let id = format!("file:{}", self.active);
        self.select_file_tab(&id, &path, None);
    }
    pub(super) fn open_file(&mut self, path: PathBuf, dir: bool) {
        if dir {
            let id = self.files_ui.active.clone();
            if let Some(tab) = self.files_ui.tabs.get_mut(&id) {
                if !tab.expanded.remove(&path) {
                    tab.expanded.insert(path.clone());
                }
            }
            self.files_ui.directory(&id, path);
        } else {
            if let Some(tab) = self.files_ui.tabs.get_mut(&self.files_ui.active) {
                tab.selected = Some(path.clone());
                tab.source = false;
            }
            self.files_ui.file(path);
        }
    }
    pub(super) fn poll_files_ui(&mut self, cx: &mut Context<Self>) {
        if self
            .files_ui
            .process_poll_at
            .is_none_or(|t| t.elapsed().as_millis() >= 250)
        {
            self.files_ui.process_poll_at = Some(Instant::now());
            let processes = backchat_core::background_process::list(Some(&self.active));
            if processes != self.files_ui.processes {
                self.files_ui.processes = processes;
                cx.notify();
            }
            let open = self
                .side_tabs_snapshot()
                .into_iter()
                .filter(|t| t["type"] == "process")
                .filter_map(|t| t["payload"].as_str().map(str::to_owned))
                .collect::<HashSet<_>>();
            self.files_ui
                .background_views
                .borrow_mut()
                .retain(|id, _| open.contains(id));
            if !open.is_empty() {
                cx.notify();
            }
        }

        while let Ok(reply) = self.files_ui.rx.try_recv() {
            match reply {
                Reply::Dir(id, path, rows) => {
                    if let Some(t) = self.files_ui.tabs.get_mut(&id) {
                        t.pending.remove(&path);
                        let errors = rows
                            .iter()
                            .filter_map(|r| r["error"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n");
                        if errors.is_empty() {
                            t.errors.remove(&path);
                        } else {
                            t.errors.insert(path.clone(), errors);
                        }
                        t.cache.insert(
                            path,
                            rows.into_iter()
                                .filter(|r| r.get("error").is_none())
                                .collect(),
                        );
                    }
                }
                Reply::File(path, loaded) => {
                    self.files_ui.loading.remove(&path);
                    self.files_ui.loaded.insert(path, loaded);
                }
                Reply::Environment(task, value) => {
                    if task == self.active {
                        self.files_ui.environment = value;
                        self.files_ui.environment_task = task;
                        self.files_ui.environment_at = Some(Instant::now());
                    }
                    self.files_ui.environment_loading = false;
                }
                Reply::Compare(result) => match result {
                    Ok(v) => self.files_ui.comparison = Some(v),
                    Err(e) => self.notice = Some(e),
                },
            }
            cx.notify();
        }
        if self.files_ui.overview
            && !self.files_ui.environment_loading
            && (self.files_ui.environment_task != self.active
                || self
                    .files_ui
                    .environment_at
                    .is_none_or(|i| i.elapsed().as_secs() >= 30))
        {
            self.refresh_file_environment();
        }
    }
    fn refresh_file_environment(&mut self) {
        self.files_ui.environment_loading = true;
        let tx = self.files_ui.tx.clone();
        let id = self.active.clone();
        let remote = self.is_openma();
        let tasks = self.openma.tasks.clone();
        let session = self.sessions.iter().find(|s| s.id == id);
        let mut paths = vec![self.cwd.clone()];
        let env = session.and_then(|s| s.workspace_id.clone());
        if let Some(s) = session {
            paths.extend(
                s.additional_directories
                    .clone()
                    .unwrap_or_default()
                    .into_iter()
                    .map(PathBuf::from),
            );
        }
        self.files_ui.executor.spawn(async move {
            let value = if remote {
                match tasks {
                    Some(t) => t
                        .environment(&id)
                        .await
                        .unwrap_or_else(|e| json!({"error":e.to_string()})),
                    None => json!({"error":"Remote task runtime is unavailable"}),
                }
            } else {
                backchat_core::task_environment::read_local_environment(env.as_deref(), &paths)
                    .await
            };
            let _ = tx.send(Reply::Environment(id, value));
        });
    }
    pub(super) fn toggle_resources(&mut self, cx: &mut Context<Self>) {
        self.files_ui.overview = !self.files_ui.overview;
        self.files_ui.environment_at = None;
        cx.notify();
    }
    fn file_icon_button(&self, id: impl Into<SharedString>, name: &'static str) -> Stateful<Div> {
        let t = self.theme;
        div()
            .id(ElementId::Name(id.into()))
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .text_color(t.subtle)
            .hover(move |d| d.bg(t.hover).text_color(t.fg))
            .cursor_pointer()
            .child(icon(name, 14.).text_color(t.subtle))
    }
    fn file_select(&mut self, path: PathBuf, dir: bool, cx: &mut Context<Self>) {
        let id = self.files_ui.active.clone();
        if let Some(t) = self.files_ui.tabs.get_mut(&id) {
            t.focus = Some(path.clone());
        }
        self.open_file(path.clone(), dir);
        if !dir {
            self.patch_side_tool(&id, json!({"previewPath":path}), cx);
        }
        cx.notify();
    }
    fn file_rows(&self) -> Vec<(PathBuf, bool, usize)> {
        fn walk(t: &FileTab, path: &Path, depth: usize, out: &mut Vec<(PathBuf, bool, usize)>) {
            if let Some(rows) = t.cache.get(path) {
                for row in rows {
                    let p = path.join(row["name"].as_str().unwrap_or(""));
                    let dir = row["isDir"] == true;
                    out.push((p.clone(), dir, depth));
                    if dir && t.expanded.contains(&p) {
                        walk(t, &p, depth + 1, out);
                    }
                }
            }
        }
        let mut out = vec![];
        if let Some(t) = self.files_ui.tabs.get(&self.files_ui.active) {
            walk(t, &t.root, 0, &mut out);
        }
        out
    }
    fn file_key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        let rows = self.file_rows();
        if rows.is_empty() {
            return;
        }
        let Some(tab) = self.files_ui.tabs.get(&self.files_ui.active) else {
            return;
        };
        let index = rows
            .iter()
            .position(|(p, _, _)| Some(p) == tab.focus.as_ref())
            .unwrap_or(0);
        let mut at = index;
        match key {
            "down" => at = (index + 1).min(rows.len() - 1),
            "up" => at = index.saturating_sub(1),
            "home" => at = 0,
            "end" => at = rows.len() - 1,
            "right" => {
                let (p, dir, _) = &rows[index];
                if *dir && !tab.expanded.contains(p) {
                    self.file_select(p.clone(), true, cx);
                } else {
                    at = (index + 1).min(rows.len() - 1);
                }
            }
            "left" => {
                let (p, dir, _) = &rows[index];
                if *dir && tab.expanded.contains(p) {
                    self.file_select(p.clone(), true, cx);
                } else if let Some(parent) = p.parent() {
                    at = rows
                        .iter()
                        .position(|(p, _, _)| p == parent)
                        .unwrap_or(index);
                }
            }
            "enter" | "space" => {
                let (p, dir, _) = &rows[index];
                self.file_select(p.clone(), *dir, cx);
            }
            _ => return,
        }
        if let Some(t) = self.files_ui.tabs.get_mut(&self.files_ui.active) {
            t.focus = Some(rows[at].0.clone());
        }
        w.focus(&self.files_ui.focus);
        cx.notify();
    }
    pub(super) fn render_files_content(&self, cx: &Context<Self>) -> Div {
        let Some(tab) = self.files_ui.tabs.get(&self.files_ui.active) else {
            return div().child(self.tr("Loading…", "加载中…"));
        };
        let preview = tab.selected.clone();
        let mut panel = div().flex().h_full().min_h_0().min_w_0();
        if let Some(path) = &preview {
            panel = panel.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.render_artifact_content(path, cx)),
            );
        }
        let root = tab.root.clone();
        let label = root
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let tabid = self.files_ui.active.clone();
        let mut header = div()
            .h(px(40.))
            .flex_shrink_0()
            .px_2()
            .flex()
            .gap_1()
            .items_center()
            .child(
                div()
                    .id("file-tree-root")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_1()
                    .py_1()
                    .text_color(self.theme.muted)
                    .cursor_pointer()
                    .child(icon("folder-open.svg", 16.).text_color(self.theme.muted))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(label),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let receive = cx.prompt_for_paths(PathPromptOptions {
                            files: false,
                            directories: true,
                            multiple: false,
                            prompt: Some("Select".into()),
                        });
                        let id = tabid.clone();
                        cx.spawn(async move |weak, cx| {
                            if let Ok(Ok(Some(paths))) = receive.await {
                                if let Some(path) = paths.first() {
                                    let path = path.clone();
                                    let _ = weak.update(cx, |s, cx| {
                                        s.select_file_tab(&id, &path, None);
                                        s.patch_side_tool(
                                            &id,
                                            json!({"payload":path,"previewPath":null}),
                                            cx,
                                        );
                                        cx.notify();
                                    });
                                }
                            }
                        })
                        .detach();
                    })),
            )
            .child(
                self.file_icon_button("files-collapse", "list-checks.svg")
                    .on_click(cx.listener(|s, _, _, cx| {
                        if let Some(t) = s.files_ui.tabs.get_mut(&s.files_ui.active) {
                            t.expanded.clear()
                        }
                        cx.notify()
                    })),
            )
            .child(
                self.file_icon_button("files-refresh", "refresh.svg")
                    .on_click(cx.listener(|s, _, _, cx| {
                        let id = s.files_ui.active.clone();
                        if let Some(t) = s.files_ui.tabs.get(&id) {
                            let dirs = t
                                .expanded
                                .iter()
                                .cloned()
                                .chain([t.root.clone()])
                                .collect::<Vec<_>>();
                            for d in dirs {
                                s.files_ui.directory(&id, d);
                            }
                        }
                        cx.notify()
                    })),
            );
        let mut list = div()
            .id("file-tree-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_3()
            .track_focus(&self.files_ui.focus)
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                s.file_key(&e.keystroke.key, w, cx);
                cx.stop_propagation();
            }));
        let rows = self.file_rows();
        for (i, (path, dir, depth)) in rows.iter().enumerate() {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let open = tab.expanded.contains(path);
            let image = if *dir {
                fs::folder_icon(&name, open, !self.theme.dark)
            } else {
                fs::file_icon(&name, !self.theme.dark)
            };
            let active = tab.selected.as_ref() == Some(path) || tab.focus.as_ref() == Some(path);
            let p = path.clone();
            let p2 = p.clone();
            let d = *dir;
            let t = self.theme;
            let mut row = div()
                .id(("file-tree-entry", i))
                .relative()
                .h(px(28.))
                .w_full()
                .flex()
                .items_center()
                .gap(px(6.))
                .pl(px(*depth as f32 * 16. + 4.))
                .pr_2()
                .rounded_md()
                .text_color(if active { t.fg } else { t.muted })
                .when(active, |x| x.bg(t.hover))
                .hover(move |x| x.bg(t.hover))
                .cursor_pointer()
                .on_click(cx.listener(move |s, _, w, cx| {
                    w.focus(&s.files_ui.focus);
                    s.file_select(p.clone(), d, cx)
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                        s.files_ui.menu = Some((p2.clone(), d, e.position));
                        cx.notify()
                    }),
                );
            for level in 0..*depth {
                row = row.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(level as f32 * 16. + 11.))
                        .w(px(1.))
                        .bg(t.border),
                );
            }
            row = row
                .child(div().size(px(14.)).flex_shrink_0().when(*dir, |x| {
                    x.child(
                        icon(
                            if open {
                                "chevron-down.svg"
                            } else {
                                "chevron-right.svg"
                            },
                            12.,
                        )
                        .text_color(t.muted),
                    )
                }))
                .child(
                    img(SharedString::from(format!("material/{image}.svg")))
                        .size(px(16.))
                        .flex_shrink_0(),
                )
                .child(div().truncate().child(name));
            if tab.pending.contains(path) {
                row = row.child(div().ml_auto().child("…"));
            }
            list = list.child(row);
        }
        for error in tab.errors.values() {
            list = list.child(
                div()
                    .p_2()
                    .text_color(self.theme.danger)
                    .child(error.clone()),
            );
        }
        if rows.is_empty() {
            list = list.child(div().px_3().py_4().text_color(self.theme.subtle).child(
                if !tab.pending.is_empty() {
                    self.tr("Loading…", "加载中…")
                } else if tab.errors.is_empty() {
                    self.tr("Empty folder", "此文件夹为空")
                } else {
                    ""
                },
            ));
        }
        let tree = div()
            .flex()
            .flex_col()
            .min_h_0()
            .text_size(px(12.))
            .when(preview.is_some(), |d| {
                d.w(px((self.browser_panel.width * 0.32).clamp(160., 280.)))
                    .flex_shrink_0()
                    .border_l_1()
                    .border_color(self.theme.border)
            })
            .when(preview.is_none(), |d| d.flex_1().min_w_0())
            .child(header)
            .child(list);
        panel.child(tree)
    }
    pub(super) fn render_artifact_content(&self, path: &Path, cx: &Context<Self>) -> Div {
        let loaded = self.files_ui.loaded.get(path);
        let is_md = loaded.is_some_and(|l| matches!(l.language.as_str(), "markdown" | "mdx"));
        let source = self
            .files_ui
            .tabs
            .get(&self.files_ui.active)
            .is_some_and(|t| t.source);
        let p = path.to_owned();
        let p2 = p.clone();
        let name = fs::filename(&path.to_string_lossy()).to_owned();
        let ext = fs::extension(&name).to_owned();
        let mut header = div()
            .h(px(44.))
            .flex_shrink_0()
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(self.theme.border)
            .child(icon("file-text.svg", 14.).text_color(self.theme.muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(name.clone()),
                    )
                    .when(!ext.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(10.))
                                .text_color(self.theme.subtle)
                                .child(ext.to_uppercase()),
                        )
                    }),
            );
        if is_md {
            for (value, label) in [(false, "eye.svg"), (true, "code.svg")] {
                header = header.child(
                    self.file_icon_button(format!("file-mode-{value}"), label)
                        .when(source == value, |d| d.bg(self.theme.hover))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if let Some(t) = s.files_ui.tabs.get_mut(&s.files_ui.active) {
                                t.source = value
                            }
                            cx.notify()
                        })),
                );
            }
        }
        if loaded.is_some_and(|l| matches!(l.preview["kind"].as_str(), Some("document" | "web"))) {
            header = header.child(
                self.file_icon_button("file-tab-preview", "eye.svg")
                    .on_click(cx.listener(move |s, _, _, cx| s.preview_file_browser(&p, cx))),
            );
        }
        header = header
            .child(
                self.file_icon_button("file-preview-close", "x.svg")
                    .on_click(cx.listener(|s, _, _, cx| {
                        let id = s.files_ui.active.clone();
                        if let Some(t) = s.files_ui.tabs.get_mut(&id) {
                            t.selected = None;
                        }
                        s.patch_side_tool(&id, json!({"previewPath":null}), cx);
                        cx.notify()
                    })),
            )
            .child(
                div()
                    .id("file-open-in")
                    .h(px(28.))
                    .px(px(10.))
                    .rounded_lg()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .bg(self.theme.fg)
                    .text_color(self.theme.bg)
                    .text_size(px(12.))
                    .cursor_pointer()
                    .child("Open in")
                    .child(icon("chevron-down.svg", 14.).text_color(self.theme.bg))
                    .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                        s.files_ui.open_menu = Some((p2.clone(), e.position()));
                        cx.notify()
                    })),
            );
        let mut pane = div()
            .flex()
            .flex_col()
            .h_full()
            .min_h_0()
            .min_w_0()
            .child(header);
        let Some(loaded) = loaded else {
            return pane.child(
                div()
                    .p_4()
                    .text_size(px(12.))
                    .text_color(self.theme.subtle)
                    .child(self.tr("Loading…", "加载中…")),
            );
        };
        let content = &loaded.content;
        let mut body = div()
            .id("file-preview-body")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_scroll();
        match content["kind"].as_str() {
            Some("text") => {
                let text = content["content"].as_str().unwrap_or("");
                body = if is_md && !source {
                    body.px_5().py_4().child(crate::markdown::render_in(
                        text,
                        self.theme,
                        path.parent(),
                    ))
                } else {
                    body.child(crate::syntax::render_code_numbered(
                        text,
                        &loaded.language,
                        self.theme,
                        true,
                    ))
                };
                if content["truncated"] == true {
                    body = body.child(
                        div()
                            .px_4()
                            .pb_4()
                            .text_size(px(12.))
                            .text_color(self.theme.subtle)
                            .child(format!(
                                "Showing the first 2 MB of {}.",
                                fs::format_bytes(content["size"].as_u64().unwrap_or(0))
                            )),
                    );
                }
            }
            Some("image") => {
                body = body.flex().items_center().justify_center().p_4();
                if let Some(image) = file_image(content) {
                    body = body.child(
                        img(image)
                            .max_w_full()
                            .max_h_full()
                            .object_fit(ObjectFit::Contain),
                    );
                }
            }
            kind => {
                let message = match kind {
                    Some("binary") => "This file can't be shown as text.".into(),
                    Some("too-large") => format!(
                        "This file is too large to preview ({}).",
                        fs::format_bytes(content["size"].as_u64().unwrap_or(0))
                    ),
                    Some("directory") => "This is a folder".into(),
                    Some("error") => content["message"]
                        .as_str()
                        .unwrap_or("Could not read file")
                        .into(),
                    _ => "This item can't be previewed.".into(),
                };
                let p = path.to_owned();
                body = body.flex().items_center().justify_center().p_8().child(
                    div()
                        .max_w(px(280.))
                        .text_center()
                        .child(icon("file.svg", 36.).text_color(self.theme.subtle))
                        .child(div().mt_3().text_size(px(14.)).child(name))
                        .child(
                            div()
                                .mt_1()
                                .text_size(px(12.))
                                .text_color(self.theme.muted)
                                .child(message),
                        )
                        .child(
                            self.button(
                                "file-default-app",
                                self.tr("Open with default app", "使用默认应用打开"),
                            )
                            .mt_4()
                            .on_click(cx.listener(move |_, _, _, cx| open_default(&p, cx))),
                        ),
                );
            }
        }
        pane.child(body)
    }
    fn preview_file_browser(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(loaded) = self.files_ui.loaded.get(path) {
            let p = loaded.preview["previewPath"]
                .as_str()
                .map(PathBuf::from)
                .unwrap_or_else(|| path.into());
            if let Ok(url) = url::Url::from_file_path(&p) {
                self.open_browser_url(url.as_str(), cx);
            }
        }
    }
    pub(super) fn render_files(&self, cx: &Context<Self>) -> Div {
        div()
            .w(px(self.browser_panel.width))
            .min_w(px(280.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(self.theme.border)
            .bg(self.theme.bg)
            .child(
                div()
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .px_3()
                    .child(self.tr("Files", "文件"))
                    .child(div().flex_1())
                    .child(
                        self.file_icon_button("files-hide", "x.svg")
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.right = false;
                                cx.notify()
                            })),
                    ),
            )
            .child(self.render_files_content(cx))
    }
    pub(super) fn render_resource_overlay(&self, cx: &Context<Self>) -> Div {
        let mut out = div().when(
            self.files_ui.overview
                || self.files_ui.comparison.is_some()
                || self.files_ui.menu.is_some()
                || self.files_ui.open_menu.is_some(),
            |d| d.absolute().inset_0(),
        );
        if self.files_ui.overview {
            out = out.child(
                div()
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, _, cx| {
                            s.files_ui.overview = false;
                            cx.notify()
                        }),
                    )
                    .child(self.render_resources(cx)),
            );
        }
        if let Some(compare) = &self.files_ui.comparison {
            out = out.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, _, cx| {
                            s.files_ui.comparison = None;
                            cx.notify()
                        }),
                    )
                    .child(
                        div()
                            .w(px(672.))
                            .max_w_full()
                            .rounded_xl()
                            .border_1()
                            .border_color(self.theme.border)
                            .bg(self.theme.bg)
                            .p_6()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .child(format!(
                                        "{} → {}",
                                        compare["baseBranch"].as_str().unwrap_or(""),
                                        compare["headBranch"].as_str().unwrap_or("")
                                    ))
                                    .child(
                                        self.file_icon_button("compare-close", "x.svg").on_click(
                                            cx.listener(|s, _, _, cx| {
                                                s.files_ui.comparison = None;
                                                cx.notify()
                                            }),
                                        ),
                                    ),
                            )
                            .child(div().mt_2().text_color(self.theme.muted).child(format!(
                                "+{} -{}",
                                compare["insertions"], compare["deletions"]
                            )))
                            .child(
                                div()
                                    .id("compare-files")
                                    .mt_4()
                                    .max_h(px(self.viewport_height * 0.6))
                                    .overflow_scroll()
                                    .p_3()
                                    .rounded_lg()
                                    .bg(self.theme.panel)
                                    .font_family("Menlo")
                                    .text_size(px(12.))
                                    .child(
                                        compare["files"]
                                            .as_array()
                                            .map(|a| {
                                                a.iter()
                                                    .map(|f| {
                                                        format!(
                                                            "{} +{} -{}",
                                                            f["path"].as_str().unwrap_or(""),
                                                            display_number(&f["insertions"]),
                                                            display_number(&f["deletions"])
                                                        )
                                                    })
                                                    .collect::<Vec<_>>()
                                                    .join("\n")
                                            })
                                            .filter(|s| !s.is_empty())
                                            .unwrap_or_else(|| {
                                                self.tr("No branch changes", "没有分支变更").into()
                                            }),
                                    ),
                            ),
                    ),
            );
        }
        if let Some((path, dir, point)) = &self.files_ui.menu {
            let mut menu = div()
                .absolute()
                .left(point.x)
                .top(point.y)
                .w(px(200.))
                .p_1()
                .rounded_lg()
                .border_1()
                .border_color(self.theme.border)
                .bg(self.theme.panel)
                .shadow_lg();
            for (action, label) in [
                ("open", self.tr("Open", "打开")),
                ("reveal", self.tr("Reveal in Finder", "在访达中显示")),
                ("copy", self.tr("Copy path", "复制路径")),
                ("relative", self.tr("Copy relative path", "复制相对路径")),
            ] {
                if *dir && action == "open" {
                    continue;
                }
                let p = path.clone();
                menu = menu.child(
                    self.button(format!("file-menu-{action}"), label)
                        .w_full()
                        .h(px(32.))
                        .justify_start()
                        .text_size(px(12.))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            match action {
                                "open" => s.file_select(p.clone(), false, cx),
                                "reveal" => cx.reveal_path(&p),
                                "copy" => cx.write_to_clipboard(ClipboardItem::new_string(
                                    p.display().to_string(),
                                )),
                                "relative" => {
                                    let root = s
                                        .files_ui
                                        .tabs
                                        .get(&s.files_ui.active)
                                        .map(|t| t.root.clone())
                                        .unwrap_or_default();
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        p.strip_prefix(root).unwrap_or(&p).display().to_string(),
                                    ));
                                }
                                _ => {}
                            }
                            s.files_ui.menu = None;
                            cx.notify()
                        })),
                );
            }
            out = out.child(
                div()
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, _, cx| {
                            s.files_ui.menu = None;
                            cx.notify()
                        }),
                    )
                    .child(menu),
            );
        }
        if let Some((path, point)) = &self.files_ui.open_menu {
            let mut menu = div()
                .absolute()
                .left(px((f32::from(point.x) - 200.).max(8.)))
                .top(px(f32::from(point.y) + 20.))
                .w(px(208.))
                .p(px(6.))
                .rounded_lg()
                .border_1()
                .border_color(self.theme.border)
                .bg(self.theme.panel)
                .shadow_lg();
            for (action, label) in [
                ("open", "Default app"),
                ("reveal", self.tr("Reveal in Finder", "在访达中显示")),
            ] {
                let p = path.clone();
                menu = menu.child(
                    self.button(format!("file-open-{action}"), label)
                        .w_full()
                        .h(px(32.))
                        .justify_start()
                        .text_size(px(12.))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if action == "open" {
                                open_default(&p, cx)
                            } else {
                                cx.reveal_path(&p)
                            }
                            s.files_ui.open_menu = None;
                            cx.notify()
                        })),
                );
            }
            out = out.child(
                div()
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, _, cx| {
                            s.files_ui.open_menu = None;
                            cx.notify()
                        }),
                    )
                    .child(menu),
            );
        }
        out
    }
}
fn open_default(path: &Path, cx: &mut App) {
    if let Ok(url) = url::Url::from_file_path(path) {
        cx.open_url(url.as_str())
    }
}
fn file_image(content: &Value) -> Option<ImageSource> {
    use base64::Engine;
    let data = content["dataUrl"].as_str()?;
    let (header, data) = data.split_once(',')?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    let format = match header.split(';').next()?.strip_prefix("data:")? {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::Webp,
        "image/svg+xml" => ImageFormat::Svg,
        _ => {
            let decoded = ::image::load_from_memory(&bytes).ok()?;
            let mut out = std::io::Cursor::new(Vec::new());
            decoded.write_to(&mut out, ::image::ImageFormat::Png).ok()?;
            return Some(ImageSource::Image(Arc::new(Image::from_bytes(
                ImageFormat::Png,
                out.into_inner(),
            ))));
        }
    };
    Some(ImageSource::Image(Arc::new(Image::from_bytes(
        format, bytes,
    ))))
}
impl Backchat {
    fn file_resource_row(
        &self,
        id: impl Into<SharedString>,
        name: &'static str,
        label: String,
    ) -> Stateful<Div> {
        let t = self.theme;
        div()
            .id(ElementId::Name(id.into()))
            .flex()
            .items_center()
            .h(px(32.))
            .w_full()
            .min_w_0()
            .gap_2()
            .px_2()
            .rounded_lg()
            .text_size(px(13.))
            .text_color(t.fg)
            .cursor_pointer()
            .hover(move |d| d.bg(t.panel))
            .child(icon(name, 16.).text_color(t.fg))
            .child(div().truncate().child(label))
    }
    fn resource_snapshot(&self) -> Value {
        let mut v = self
            .store
            .as_ref()
            .and_then(|s| s.list_side_workspaces().ok())
            .and_then(|s| s.into_iter().find(|s| s.task_id == self.active))
            .and_then(|s| serde_json::from_str::<Value>(&s.state_json).ok())
            .unwrap_or(json!({}));
        v["tabs"] = json!(self.side_tabs_snapshot());
        v
    }
    fn resource_artifacts(&self, snapshot: &Value) -> Value {
        use backchat_core::session_artifacts as a;
        let mut files = snapshot["artifacts"]["files"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mut sources = snapshot["artifacts"]["sources"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let agent = self
            .sessions
            .iter()
            .find(|s| s.id == self.active)
            .map(|s| s.agent_id.as_str())
            .unwrap_or(&self.selected_agent);
        if let Some(chat) = self.chats.get(&self.active) {
            for message in &chat.messages {
                if message.kind == "user" {
                    for attachment in message.detail["attachments"]
                        .as_array()
                        .into_iter()
                        .flatten()
                    {
                        if let Some(path) = attachment.as_str().or(attachment["path"].as_str()) {
                            let label = attachment["name"]
                                .as_str()
                                .unwrap_or_else(|| fs::filename(path));
                            sources = a::dedupe(
                                &sources,
                                &[json!({"kind":"file","uri":path,"label":label})],
                                50,
                                true,
                            );
                        }
                    }
                }
                if message.kind == "projection" {
                    for tool in message.detail["tools"].as_array().into_iter().flatten() {
                        let found = a::provider_tool(agent, tool);
                        files = a::dedupe(
                            &files,
                            found["outputs"]["files"].as_array().unwrap(),
                            50,
                            false,
                        );
                        sources =
                            a::dedupe(&sources, found["sources"].as_array().unwrap(), 50, true);
                    }
                }
            }
        }
        json!({"files":files,"sources":sources})
    }
    fn render_resources(&self, cx: &Context<Self>) -> Stateful<Div> {
        let l = self.layout();
        let snapshot = self.resource_snapshot();
        let artifacts = self.resource_artifacts(&snapshot);
        let active = self.chats.get(&self.active);
        let status = if active.is_some_and(|c| c.running) {
            self.tr("Working", "工作中")
        } else if active.is_some_and(|c| c.starting) {
            self.tr("Starting", "启动中")
        } else if active.is_some_and(|c| c.error.is_some()) {
            self.tr("Needs attention", "需要处理")
        } else {
            self.tr("Ready", "就绪")
        };
        let mut nav = div()
            .id("task-resource-menu")
            .absolute()
            .right(px(l.shell.stage_inset))
            .top(px(l.shell.resource_top))
            .w(px(l.shell.resource_width))
            .max_h(px((self.viewport_height
                - l.shell.resource_top
                - l.shell.stage_inset)
                .min(self.viewport_height * 0.75)))
            .overflow_y_scroll()
            .rounded(px(16.))
            .border_1()
            .border_color(self.theme.border)
            .bg(self.theme.bg)
            .p_3()
            .text_size(px(12.))
            .flex()
            .flex_col()
            .gap_4()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.tr("Task", "任务")),
                    )
                    .child(div().text_color(self.theme.muted).child(status)),
            );
        let mut env = div().flex().flex_col().gap_1();
        if self.files_ui.environment_loading {
            env = env.child(
                div()
                    .px_2()
                    .text_color(self.theme.subtle)
                    .child(self.tr("Loading environment…", "加载环境中…")),
            );
        }
        if let Some(error) = self.files_ui.environment["error"].as_str() {
            env = env.child(
                div()
                    .px_2()
                    .text_color(self.theme.subtle)
                    .child(format!("Environment unavailable: {error}")),
            );
        }
        for (index, checkout) in self.files_ui.environment["checkouts"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let path = checkout["path"].as_str().unwrap_or("");
            let branch = checkout["branch"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| {
                    checkout["headSha"]
                        .as_str()
                        .map(|s| s.chars().take(8).collect())
                })
                .unwrap_or_else(|| self.tr("Current branch unknown", "当前分支未知").into());
            let mut item = div()
                .rounded_lg()
                .border_1()
                .border_color(self.theme.border)
                .bg(self.theme.panel)
                .px_2()
                .py(px(6.))
                .child(
                    div()
                        .truncate()
                        .py_1()
                        .text_color(self.theme.muted)
                        .child(fs::filename(path).to_owned()),
                );
            let mut line = div()
                .flex()
                .items_center()
                .gap_2()
                .text_color(self.theme.muted)
                .child(icon("branch.svg", 14.).text_color(self.theme.muted))
                .child(div().truncate().child(branch));
            if !checkout["changes"].is_null() {
                line = line
                    .child(
                        div()
                            .ml_auto()
                            .text_size(px(11.))
                            .text_color(rgb(0x22863a))
                            .child(format!("+{}", checkout["changes"]["insertions"])),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(self.theme.danger)
                            .child(format!("-{}", checkout["changes"]["deletions"])),
                    );
            }
            item = item.child(line);
            if let Some(url) = checkout["repositoryUrl"].as_str() {
                item = item.child(
                    div()
                        .mt_1()
                        .truncate()
                        .text_size(px(10.))
                        .text_color(self.theme.subtle)
                        .child(url.to_owned()),
                );
            }
            if !checkout["configuredRevision"].is_null() {
                let r = &checkout["configuredRevision"];
                item = item.child(div().mt_1().text_color(self.theme.muted).child(format!(
                        "{}: {}",
                        self.tr("Configured checkout", "配置的检出版本"),
                        r[if r["type"] == "branch" { "name" } else { "sha" }]
                            .as_str()
                            .unwrap_or("")
                    )));
            }
            if checkout["state"] != "live" {
                item = item.child(div().mt_1().text_color(self.theme.subtle).child(self.tr(
                    "Live Git and review status unavailable",
                    "实时 Git 和评审状态不可用",
                )));
            }
            if !self.is_openma() {
                if let Some(branch) = checkout["branch"].as_str() {
                    let cwd = PathBuf::from(path);
                    let branch = branch.to_owned();
                    item = item.child(
                        self.file_resource_row(
                            format!("resource-compare-{index}"),
                            "git-compare.svg",
                            self.tr("Compare branch", "比较分支").into(),
                        )
                        .h(px(26.))
                        .text_size(px(11.))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            let tx = s.files_ui.tx.clone();
                            let cwd = cwd.clone();
                            let branch = branch.clone();
                            s.files_ui.executor.spawn(async move {
                                let result = backchat_core::git_environment::compare_git_branches(
                                    &cwd, "main", &branch,
                                )
                                .await
                                .map_err(|e| e.to_string());
                                let _ = tx.send(Reply::Compare(result));
                            });
                            cx.notify()
                        })),
                    );
                }
            }
            for (i, review) in checkout["reviews"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let url = review["url"].as_str().unwrap_or("").to_owned();
                let mut parts = vec![if review["state"] == "open" && review["draft"] == true {
                    "Draft"
                } else {
                    match review["state"].as_str() {
                        Some("merged") => "Merged",
                        Some("closed") => "Closed",
                        _ => "Open",
                    }
                }];
                match review["checks"].as_str() {
                    Some("passed") => parts.push("CI passed"),
                    Some("failed") => parts.push("CI failed"),
                    Some("pending") => parts.push("CI pending"),
                    _ => {}
                }
                match review["review"].as_str() {
                    Some("approved") => parts.push("Approved"),
                    Some("required") => parts.push("Review required"),
                    Some("changes_requested") => parts.push("Changes requested"),
                    _ => {}
                }
                item = item.child(
                    div()
                        .id((SharedString::from(format!("resource-review-{index}")), i))
                        .flex()
                        .items_center()
                        .gap_2()
                        .py(px(6.))
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|d| d.bg(self.theme.hover))
                        .child(
                            icon(
                                match review["state"].as_str() {
                                    Some("merged") => "git-merge.svg",
                                    Some("closed") => "git-pull-request-closed.svg",
                                    _ => "git-pull-request.svg",
                                },
                                16.,
                            )
                            .text_color(self.theme.fg),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().text_size(px(13.)).child(format!(
                                    "{}{} · {}",
                                    if review["kind"] == "MR" { "!" } else { "#" },
                                    review["number"],
                                    review["title"].as_str().unwrap_or("")
                                )))
                                .child(
                                    div()
                                        .truncate()
                                        .text_color(self.theme.muted)
                                        .child(parts.join(" · ")),
                                ),
                        )
                        .on_click(cx.listener(move |s, _, _, cx| s.open_link(&url, cx))),
                );
            }
            env = env.child(item);
        }
        if self.files_ui.environment["checkouts"]
            .as_array()
            .is_some_and(Vec::is_empty)
        {
            env = env.child(
                div()
                    .px_2()
                    .text_color(self.theme.subtle)
                    .child(self.tr("No repository checkouts reported", "没有报告仓库检出状态")),
            );
        }
        nav = nav.child(env);
        let mut texts = self
            .files_ui
            .manual
            .get(&self.active)
            .cloned()
            .unwrap_or_default();
        if let Some(chat) = self.chats.get(&self.active) {
            for m in &chat.messages {
                texts.push(m.text.clone());
                if m.kind == "projection" {
                    texts.push(m.detail["assistantText"].as_str().unwrap_or("").into());
                }
            }
        }
        for tab in snapshot["tabs"].as_array().into_iter().flatten() {
            if tab["type"] == "browser" {
                texts.push(tab["payload"].as_str().unwrap_or("").into())
            }
        }
        let reviews = fs::related_reviews(&texts);
        if !reviews.is_empty() {
            let mut section = self.resource_section(self.tr("Related PRs / MRs", "关联 PR / MR"));
            for (i, r) in reviews.iter().enumerate() {
                let url = r["url"].as_str().unwrap_or("").to_owned();
                let label = format!(
                    "{} · {}{}",
                    fs::filename(r["repository"].as_str().unwrap_or("")),
                    if r["kind"] == "MR" { "!" } else { "#" },
                    r["number"].as_str().unwrap_or("")
                );
                section = section.child(
                    self.file_resource_row(
                        format!("related-review-{i}"),
                        "git-pull-request.svg",
                        label,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| s.open_link(&url, cx))),
                );
            }
            nav = nav.child(section);
        }
        let source_uris = artifacts["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v["uri"].as_str())
            .collect::<HashSet<_>>();
        if !self.is_openma() {
            let outputs = artifacts["files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|p| !source_uris.contains(p))
                .collect::<Vec<_>>();
            if !outputs.is_empty() {
                let mut section = self.resource_section(self.tr("Outputs", "输出"));
                for (i, path) in outputs.iter().enumerate() {
                    let p = PathBuf::from(path);
                    let label = fs::filename(path).to_owned();
                    section = section.child(
                        self.file_resource_row(
                            format!("resource-output-{i}"),
                            "file.svg",
                            label.clone(),
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.open_side_tool(
                                "artifact",
                                p.display().to_string(),
                                label.clone(),
                                cx,
                            );
                            s.files_ui.overview = false;
                            cx.notify()
                        })),
                    );
                }
                nav = nav.child(section);
            }
        }
        let sources = artifacts["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| !self.is_openma() || s["kind"] == "web")
            .collect::<Vec<_>>();
        if !sources.is_empty() {
            let mut section = self.resource_section(self.tr("Sources", "来源"));
            for (i, source) in sources.iter().enumerate() {
                let uri = source["uri"].as_str().unwrap_or("").to_owned();
                let label = source["label"]
                    .as_str()
                    .unwrap_or_else(|| fs::filename(&uri))
                    .to_owned();
                let web = source["kind"] == "web";
                section = section.child(
                    self.file_resource_row(
                        format!("resource-source-{i}"),
                        if web { "globe.svg" } else { "file.svg" },
                        label.clone(),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if web {
                            s.open_link(&uri, cx)
                        } else {
                            s.open_side_tool("artifact", uri.clone(), label.clone(), cx);
                        }
                        s.files_ui.overview = false;
                        cx.notify()
                    })),
                );
            }
            nav = nav.child(section);
        }
        if !self.is_openma() && !self.files_ui.processes.is_empty() {
            let mut section = self.resource_section(self.tr("Processes", "进程"));
            for process in &self.files_ui.processes {
                let id = process["terminalId"].as_str().unwrap_or("").to_owned();
                let label = background_command(process);
                let state = backchat_core::background_process::presentation(process, false);
                let label_for_tab = label.clone();
                section = section.child(
                    self.file_resource_row(
                        format!("background-process-{id}"),
                        "terminal.svg",
                        label,
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(self.theme.subtle)
                            .child(state["status"].as_str().unwrap_or("").to_string()),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.open_side_tool("process", id.clone(), label_for_tab.clone(), cx);
                        s.files_ui.overview = false;
                        cx.notify();
                    })),
                );
            }
            nav = nav.child(section);
        }
        if let Some(tabs) = snapshot["tabs"].as_array().filter(|a| !a.is_empty()) {
            let mut section = self.resource_section(self.tr("Open tabs", "打开的标签页"));
            for (i, t) in tabs.iter().enumerate() {
                let tab_id = t["id"].as_str().unwrap_or("").to_owned();
                let kind = t["type"].as_str().unwrap_or("").to_owned();
                let payload = t["payload"].as_str().unwrap_or("").to_owned();
                let label = t["label"].as_str().unwrap_or(&payload).to_owned();
                section = section.child(
                    self.file_resource_row(
                        format!("resource-tab-{i}"),
                        match kind.as_str() {
                            "browser" => "globe.svg",
                            "terminal" => "terminal.svg",
                            "chat" | "subagent" => "chat.svg",
                            _ => "file.svg",
                        },
                        label.clone(),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.activate_side_tab(&tab_id, cx);
                        s.files_ui.overview = false;
                        cx.notify()
                    })),
                );
            }
            nav = nav.child(section);
        }
        let mut footer = div().border_t_1().border_color(self.theme.border).pt_2();
        if !self.is_openma() {
            let mut tools = div().flex().gap_1();
            for (kind, glyph, label) in [
                ("file", "file.svg", self.tr("Files", "文件")),
                ("browser", "globe.svg", self.tr("Browser", "浏览器")),
                ("terminal", "terminal.svg", self.tr("Terminal", "终端")),
            ] {
                if kind == "browser" && self.config["browser"]["enabled"] == false {
                    continue;
                }
                let label = label.to_owned();
                tools = tools.child(
                    self.file_resource_row(format!("resource-open-{kind}"), glyph, label.clone())
                        .flex_1()
                        .justify_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if kind == "browser" {
                                s.open_browser_url("about:blank", cx)
                            } else if kind == "terminal" {
                                s.open_side_terminal(w, cx)
                            } else {
                                if let Some(id) = s
                                    .side_tabs_snapshot()
                                    .iter()
                                    .find(|t| t["type"] == kind)
                                    .and_then(|t| t["id"].as_str())
                                    .map(str::to_owned)
                                {
                                    s.activate_side_tab(&id, cx);
                                } else {
                                    s.open_side_tool(
                                        kind,
                                        s.cwd.display().to_string(),
                                        label.clone(),
                                        cx,
                                    );
                                }
                            }
                            s.files_ui.overview = false;
                            cx.notify()
                        })),
                );
            }
            footer = footer.child(tools);
        }
        footer = footer.child(
            self.file_resource_row(
                "resource-add-review",
                "plus.svg",
                self.tr("Link PR / MR", "关联 PR / MR").into(),
            )
            .on_click(cx.listener(|s, _, w, cx| {
                s.files_ui.adding = !s.files_ui.adding;
                if s.files_ui.adding {
                    w.focus(&s.files_ui.review.read(cx).focus);
                }
                cx.notify()
            })),
        );
        if self.files_ui.adding {
            footer = footer.child(
                div()
                    .mt_2()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.tr("PR or MR URL", "PR 或 MR 网址"))
                    .child(
                        div()
                            .border_1()
                            .border_color(self.theme.border)
                            .rounded_lg()
                            .p_2()
                            .child(self.files_ui.review.clone()),
                    )
                    .child(
                        self.button(
                            "resource-save-review",
                            self.tr("Link PR / MR", "关联 PR / MR"),
                        )
                        .on_click(cx.listener(|s, _, _, cx| {
                            let text = s.files_ui.review.read(cx).text().trim().to_string();
                            let found = fs::related_reviews(&[text]);
                            let Some(url) = found.first().and_then(|v| v["url"].as_str()) else {
                                s.notice = Some("Enter a valid PR or MR URL.".into());
                                cx.notify();
                                return;
                            };
                            let list = s.files_ui.manual.entry(s.active.clone()).or_default();
                            if !list.iter().any(|v| v == url) {
                                list.push(url.into());
                            }
                            match std::fs::write(
                                s.files_ui.root.join("backchat-related-reviews.json"),
                                serde_json::to_vec(&s.files_ui.manual).unwrap_or_default(),
                            ) {
                                Ok(()) => {
                                    s.files_ui.adding = false;
                                    s.files_ui
                                        .review
                                        .update(cx, |i, cx| i.set_text(String::new(), cx));
                                }
                                Err(e) => {
                                    s.notice =
                                        Some(format!("Could not save this link. Try again. {e}"))
                                }
                            }
                            cx.notify()
                        })),
                    ),
            );
        }
        nav.child(footer)
    }
    fn resource_section(&self, label: &str) -> Div {
        div().flex().flex_col().child(
            div()
                .px_2()
                .pb_1()
                .text_size(px(12.))
                .text_color(self.theme.muted)
                .child(label.to_owned()),
        )
    }
}
impl Backchat {
    pub(crate) fn files_test_snapshot(&self) -> Value {
        let tab = self.files_ui.tabs.get(&self.files_ui.active);
        json!({"session":self.active,"tab":self.files_ui.active,"root":tab.map(|t|t.root.clone()),"selected":tab.and_then(|t|t.selected.clone()),"expanded":tab.map(|t|t.expanded.iter().cloned().collect::<Vec<_>>()),"entries":self.file_rows().iter().map(|(p,d,l)|json!({"path":p,"isDir":d,"depth":l})).collect::<Vec<_>>(),"preview":tab.and_then(|t|t.selected.as_ref()).and_then(|p|self.files_ui.loaded.get(p)).map(|l|json!({"kind":l.content["kind"],"language":l.language,"truncated":l.content["truncated"],"source":tab.is_some_and(|t|t.source),"resolved":l.preview})),"overview":self.files_ui.overview,"environment":self.files_ui.environment,"comparison":self.files_ui.comparison,"sideTabs":self.side_tabs_snapshot()})
    }
}

fn display_number(v: &Value) -> String {
    v.as_f64()
        .map(|n| n.to_string())
        .unwrap_or_else(|| v.as_str().unwrap_or("").into())
}

fn background_command(process: &Value) -> String {
    std::iter::once(process["command"].as_str().unwrap_or(""))
        .chain(
            process["args"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
impl Backchat {
    pub(super) fn render_background_process(&self, id: &str, cx: &Context<Self>) -> Div {
        let snapshot = {
            let mut views = self.files_ui.background_views.borrow_mut();
            if !views.contains_key(id) {
                if let Some(view) = backchat_core::background_process::view(id) {
                    views.insert(id.into(), view);
                }
            }
            views.get(id).map(|v| v.snapshot())
        };
        let Some(snapshot) = snapshot else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(self.theme.subtle)
                .child(self.tr("Waiting for output…", "正在等待输出…"));
        };
        let command = background_command(&snapshot);
        let killing = snapshot["terminationReason"] == "user_kill" && snapshot["exited"] != true;
        let presentation = backchat_core::background_process::presentation(&snapshot, killing);
        let mut label = presentation["label"].as_str().unwrap_or("").to_owned();
        if self.zh() {
            for (en, zh) in [
                ("Running", "运行中"),
                ("Cancelling", "正在取消"),
                ("Cancelled", "已取消"),
                ("Exited", "已退出"),
                ("Failed", "失败"),
            ] {
                label = label.replacen(en, zh, 1);
            }
        }
        let mut header = div()
            .flex()
            .items_start()
            .gap_2()
            .pb_3()
            .border_b_1()
            .border_color(self.theme.border)
            .child(
                div()
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .bg(self.theme.panel)
                    .child(
                        svg()
                            .path("terminal.svg")
                            .size(px(14.))
                            .text_color(self.theme.subtle),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(command),
                    )
                    .child(
                        div()
                            .mt(px(2.))
                            .flex()
                            .gap(px(6.))
                            .text_size(px(10.))
                            .text_color(self.theme.subtle)
                            .child(label)
                            .child(
                                div()
                                    .truncate()
                                    .child(snapshot["cwd"].as_str().unwrap_or("").to_owned()),
                            ),
                    ),
            );
        if snapshot["exited"] != true {
            let id = id.to_owned();
            header = header.child(
                self.button(
                    "background-process-stop",
                    self.tr(
                        if killing { "Cancelling…" } else { "Stop" },
                        if killing { "正在取消…" } else { "停止" },
                    ),
                )
                .when(killing, |d| d.opacity(0.5))
                .on_click(cx.listener(move |_, _, _, cx| {
                    if !killing {
                        backchat_core::background_process::kill(&id);
                        cx.notify();
                    }
                })),
            );
        }
        let output = snapshot["output"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(self.tr("Waiting for output…", "正在等待输出…"))
            .to_owned();
        let mut panel = div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .px_3()
            .pb_3()
            .child(header)
            .child(
                div()
                    .id(SharedString::from(format!(
                        "background-process-output-{id}"
                    )))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .py_3()
                    .text_size(px(11.))
                    .font_family("Menlo")
                    .line_height(px(20.))
                    .text_color(self.theme.muted)
                    .child(output),
            );
        if snapshot["truncated"] == true {
            panel = panel.child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(self.theme.border)
                    .text_size(px(10.))
                    .text_color(self.theme.subtle)
                    .child(self.tr("Earlier output was truncated.", "较早的输出已被截断。")),
            )
        }
        panel
    }
}
