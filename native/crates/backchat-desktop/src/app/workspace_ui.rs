//! Original ComposerProjectControls.tsx WorkspaceChip, backed by real Git checkouts.
use super::*;
use backchat_core::workspace_service::WorkspaceService;
use std::sync::mpsc;
enum Reply {
    Listed(String, Result<Value, String>),
    Created(String, Result<Value, String>),
}
pub(super) struct WorkspaceUi {
    service: WorkspaceService,
    tx: mpsc::Sender<Reply>,
    rx: mpsc::Receiver<Reply>,
    scope: String,
    loading: bool,
    creating: bool,
    rows: Vec<Value>,
    selected: HashMap<String, String>,
    open: bool,
    intro: bool,
    seen: bool,
    view: bool,
    existing: bool,
    error: Option<String>,
    name: Entity<TextInput>,
    query: Entity<TextInput>,
    choices: HashMap<String, String>,
    explicit: HashSet<String>,
    checkout: Option<String>,
    index: usize,
    root: PathBuf,
}
impl WorkspaceUi {
    pub fn new(root: &std::path::Path, cx: &mut Context<Backchat>) -> Self {
        let (tx, rx) = mpsc::channel();
        let name = cx.new(|cx| TextInput::new("Workspace name", false, cx));
        let query = cx.new(|cx| {
            let mut i = TextInput::new("Search workspaces…", false, cx);
            i.completion_active = true;
            i
        });
        cx.subscribe(&name, |s, _, event, cx| match event {
            InputEvent::Submit { .. } => s.create_workspace(cx),
            InputEvent::Escape => {
                s.workspace_ui.open = false;
                cx.notify()
            }
            _ => cx.notify(),
        })
        .detach();
        cx.subscribe(&query, |s, _, event, cx| match event {
            InputEvent::Changed(_) => {
                s.workspace_ui.index = 0;
                cx.notify()
            }
            InputEvent::Escape => {
                s.workspace_ui.open = false;
                cx.notify()
            }
            InputEvent::Navigate(delta) => {
                let count = s.workspace_choices(cx).len() + 2;
                s.workspace_ui.index =
                    (s.workspace_ui.index as isize + delta).rem_euclid(count as isize) as usize;
                cx.notify()
            }
            InputEvent::Submit { .. } => {
                let index = s.workspace_ui.index;
                if index == 0 {
                    s.begin_workspace_create(cx)
                } else if index == 1 {
                    s.select_workspace(None, cx)
                } else if let Some(id) = s
                    .workspace_choices(cx)
                    .get(index - 2)
                    .and_then(|v| v["id"].as_str())
                {
                    let id = id.to_string();
                    s.select_workspace(Some(id), cx)
                }
            }
            _ => {}
        })
        .detach();
        Self {
            service: WorkspaceService::new(root.into()),
            tx,
            rx,
            scope: String::new(),
            loading: false,
            creating: false,
            rows: vec![],
            selected: HashMap::new(),
            open: false,
            intro: false,
            seen: root.join("backchat-workspace-intro-seen").exists(),
            view: false,
            existing: false,
            error: None,
            name,
            query,
            choices: HashMap::new(),
            explicit: HashSet::new(),
            checkout: None,
            index: 1,
            root: root.into(),
        }
    }
    pub fn apply_theme(&self, t: Theme, cx: &mut Context<Backchat>) {
        for input in [&self.name, &self.query] {
            input.update(cx, |i, cx| {
                i.foreground = t.fg;
                i.hint = t.subtle;
                cx.notify()
            });
        }
    }
}
impl Backchat {
    pub(super) fn poll_workspaces(&mut self, cx: &mut Context<Self>) {
        let draft = self.active.starts_with("draft");
        if !self.is_openma() {
            let key = format!(
                "{}\u{1f}{}",
                self.project.as_deref().unwrap_or(""),
                self.cwd.display()
            );
            if self.workspace_ui.scope != key {
                self.workspace_ui.scope = key.clone();
                self.workspace_ui.loading = true;
                self.workspace_ui.rows.clear();
                self.workspace_ui.open = false;
                self.workspace_ui.error = None;
                let service = self.workspace_ui.service.clone();
                let project = self.project.clone();
                let source = self.cwd.display().to_string();
                let tx = self.workspace_ui.tx.clone();
                std::thread::spawn(move || {
                    let result = service
                        .list_scoped(
                            project.as_deref(),
                            if project.is_some() {
                                None
                            } else {
                                Some(&source)
                            },
                        )
                        .map_err(|e| format!("{e:#}"));
                    let _ = tx.send(Reply::Listed(key, result));
                });
            }
        }
        while let Ok(reply) = self.workspace_ui.rx.try_recv() {
            match reply {
                Reply::Listed(key, result) => {
                    if key != self.workspace_ui.scope {
                        continue;
                    }
                    self.workspace_ui.loading = false;
                    match result {
                        Ok(rows) => {
                            self.workspace_ui.rows = rows.as_array().cloned().unwrap_or_default();
                            if draft
                                && !self.workspace_ui.seen
                                && !self.workspace_repositories().is_empty()
                            {
                                self.workspace_ui.open = true;
                                self.workspace_ui.intro = true;
                                self.workspace_ui.seen = true;
                                let _ = std::fs::write(
                                    self.workspace_ui.root.join("backchat-workspace-intro-seen"),
                                    "1",
                                );
                            }
                        }
                        Err(error) => self.workspace_ui.error = Some(error),
                    }
                }
                Reply::Created(draft, result) => {
                    self.workspace_ui.creating = false;
                    match result {
                        Ok(workspace) => {
                            let id = workspace["id"].as_str().unwrap_or("").to_string();
                            self.workspace_ui.selected.insert(draft.clone(), id);
                            self.workspace_ui.rows.push(workspace.clone());
                            self.refresh();
                            if self.active == draft {
                                if let Some(project) = workspace["project_id"].as_str() {
                                    self.project = Some(project.into());
                                }
                                self.workspace_ui.open = false;
                                self.workspace_ui.view = false;
                            }
                        }
                        Err(error) => self.workspace_ui.error = Some(error),
                    }
                }
            }
            cx.notify();
        }
    }
    fn workspace_repositories(&self) -> Vec<Value> {
        let live = self.workspace_ui.rows.iter().find(|v| v["kind"] == "live");
        let mut repositories = live
            .and_then(|v| v["worktrees"].as_array())
            .cloned()
            .unwrap_or_default();
        for repo in &mut repositories {
            let key = repo["repoRoot"].clone();
            let mut seen = HashSet::new();
            let own = repo.clone();
            let checkouts = std::iter::once(own)
                .chain(
                    self.workspace_ui
                        .rows
                        .iter()
                        .flat_map(|w| w["worktrees"].as_array().into_iter().flatten().cloned()),
                )
                .filter(|tree| {
                    tree["repoRoot"] == key
                        && seen.insert(tree["path"].as_str().unwrap_or("").to_string())
                })
                .collect::<Vec<_>>();
            repo["checkouts"] = json!(checkouts);
        }
        repositories
    }
    fn workspace_choices(&self, cx: &App) -> Vec<Value> {
        let query = self
            .workspace_ui
            .query
            .read(cx)
            .text()
            .trim()
            .to_lowercase();
        let repos = self.workspace_repositories();
        self.workspace_ui
            .rows
            .iter()
            .filter(|ws| {
                matches!(ws["kind"].as_str(), Some("managed" | "linked"))
                    && ws["worktrees"].as_array().is_some_and(|t| {
                        t.len() == repos.len()
                            && repos
                                .iter()
                                .all(|r| t.iter().any(|t| t["repoRoot"] == r["repoRoot"]))
                    })
                    && (query.is_empty()
                        || format!(
                            "{} {}",
                            ws["name"].as_str().unwrap_or(""),
                            ws["branch"].as_str().unwrap_or("")
                        )
                        .to_lowercase()
                        .contains(&query))
            })
            .cloned()
            .collect()
    }
    pub(in crate::app) fn start_workspace_chat(
        &mut self,
        project_id: &str,
        workspace_id: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_chat(w, cx);
        if let Some(project) = self.projects.iter().find(|p| p.id == project_id).cloned() {
            self.cwd = PathBuf::from(&project.primary_folder);
            self.project = Some(project.id.clone());
        }
        self.workspace_ui
            .selected
            .insert(self.active.clone(), workspace_id.into());
        self.workspace_ui.scope.clear();
        cx.notify();
    }
    fn select_workspace(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        if let Some(id) = id {
            self.workspace_ui.selected.insert(self.active.clone(), id);
        } else {
            self.workspace_ui.selected.remove(&self.active);
        }
        self.workspace_ui.open = false;
        cx.notify();
    }
    fn begin_workspace_create(&mut self, cx: &mut Context<Self>) {
        self.workspace_ui.intro = false;
        self.workspace_ui.view = true;
        self.workspace_ui.existing = false;
        self.workspace_ui.error = None;
        self.workspace_ui.choices.clear();
        self.workspace_ui.explicit.clear();
        self.workspace_ui
            .name
            .update(cx, |i, cx| i.set_text("", cx));
        cx.notify();
    }
    fn choose_workspace_checkout(&mut self, repo: String, path: String, cx: &mut Context<Self>) {
        let repos = self.workspace_repositories();
        self.workspace_ui.explicit.insert(repo.clone());
        let branch = repos
            .iter()
            .find(|r| r["repoRoot"] == repo)
            .and_then(|r| r["checkouts"].as_array())
            .and_then(|a| a.iter().find(|t| t["path"] == path))
            .and_then(|t| t["branch"].as_str())
            .map(str::to_string);
        self.workspace_ui.choices.insert(repo, path);
        if let Some(branch) = branch {
            for repo in repos {
                let key = repo["repoRoot"].as_str().unwrap_or("");
                if self.workspace_ui.explicit.contains(key) {
                    continue;
                }
                let matches = repo["checkouts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|t| t["branch"] == branch)
                    .collect::<Vec<_>>();
                if matches.len() == 1 {
                    self.workspace_ui
                        .choices
                        .insert(key.into(), matches[0]["path"].as_str().unwrap_or("").into());
                }
            }
        }
        self.workspace_ui.checkout = None;
        cx.notify();
    }
    fn create_workspace(&mut self, cx: &mut Context<Self>) {
        let name = self.workspace_ui.name.read(cx).text().trim().to_string();
        if name.is_empty() || self.workspace_ui.creating {
            return;
        }
        let mut input = json!({"project_id":self.project,"source_directory":if self.project.is_some(){None}else{Some(self.cwd.display().to_string())},"name":name});
        if self.workspace_ui.existing {
            input["checkouts"]=json!(self.workspace_repositories().iter().map(|repo|json!({"repoRoot":repo["repoRoot"],"path":self.workspace_ui.choices.get(repo["repoRoot"].as_str().unwrap_or("")).map(String::as_str).unwrap_or(repo["path"].as_str().unwrap_or(""))})).collect::<Vec<_>>());
        }
        let service = self.workspace_ui.service.clone();
        let draft = self.active.clone();
        let tx = self.workspace_ui.tx.clone();
        self.workspace_ui.creating = true;
        self.workspace_ui.error = None;
        std::thread::spawn(move || {
            let result = service.create(&input).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Reply::Created(draft, result));
        });
        cx.notify();
    }
    pub(super) fn apply_draft_workspace(
        &mut self,
        draft: &str,
        row: &mut SessionInput,
    ) -> anyhow::Result<()> {
        let Some(id) = self.workspace_ui.selected.get(draft).cloned() else {
            return Ok(());
        };
        let prepared=self.workspace_ui.service.prepare_session(&json!({"sessionId":row.id,"projectId":row.project_id,"sourceDirectories":std::iter::once(self.cwd.display().to_string()).chain(self.project.as_ref().and_then(|id|self.projects.iter().find(|p|&p.id==id)).into_iter().flat_map(|p|p.source_folders.clone())).collect::<Vec<_>>(),"workspaceId":id}))?;
        row.cwd = prepared["cwd"].as_str().unwrap_or(&row.cwd).into();
        row.additional_directories = Some(
            prepared["additionalDirectories"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
        );
        row.workspace_id = prepared["workspaceId"].as_str().map(str::to_string);
        row.project_id = prepared["projectId"].as_str().map(str::to_string);
        self.cwd = PathBuf::from(&row.cwd);
        self.project = row.project_id.clone();
        self.workspace_ui.selected.remove(draft);
        Ok(())
    }
    pub(super) fn workspace_escape(&mut self) -> bool {
        if self.workspace_ui.open && !self.workspace_ui.creating {
            self.workspace_ui.open = false;
            true
        } else {
            false
        }
    }
    pub(super) fn render_workspace_chip(&self, cx: &Context<Self>) -> Div {
        if self.is_openma() {
            return div();
        }
        let draft=self.active.starts_with("draft");
        if self.workspace_ui.loading {
            return div()
                .text_size(px(12.))
                .text_color(self.theme.subtle)
                .child(self.translated("common.loadingShort"));
        }
        if self.workspace_repositories().is_empty() {
            return div();
        }
        let selected_id=if draft{self.workspace_ui.selected.get(&self.active)}else{self.sessions.iter().find(|row|row.id==self.active).and_then(|row|row.workspace_id.as_ref())};
        let selected=selected_id.and_then(|id|self.workspace_ui.rows.iter().find(|w|w["id"]==*id));
        let label = selected
            .and_then(|v| v["name"].as_str())
            .map(str::to_string)
            .unwrap_or_else(|| self.translated("workspace.local"));
        div().child(
            self.composer_menu_trigger("workspace-picker", "",cx)
                .text_size(px(12.)).pl_0().pr(px(6.))
                .gap_1()
                .when(!draft,|d|d.opacity(0.5).cursor_default())
                .child(self.composer_footer_icon("branch.svg"))
                .child(div().max_w(px(160.)).truncate().child(label))
                .when(draft,|d|d.child(icon("chevron-down.svg", 10.)))
                .on_click(cx.listener(move|s, _, w, cx| {
                    if !draft{return;}
                    s.workspace_ui.open = !s.workspace_ui.open;
                    s.workspace_ui.intro = false;
                    s.workspace_ui.view = false;
                    s.workspace_ui.index = if s.workspace_ui.selected.contains_key(&s.active) {
                        2
                    } else {
                        1
                    };
                    s.workspace_ui.query.update(cx, |i, cx| i.set_text("", cx));
                    w.focus(&s.workspace_ui.query.read(cx).focus);
                    cx.notify()
                })),
        )
    }
    pub(super) fn render_workspace_overlay(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.workspace_ui.open || !self.active.starts_with("draft") {
            return None;
        }
        if self.workspace_menu_open() { return self.render_composer_menus(cx); }
        let t = self.theme;
        let width = 360.;
        let left = (if self.sidebar { 246_f32 } else { 0. } + 170.)
            .min((self.viewport_width - width - 12.).max(12.));
        let mut panel = div()
            .w(px(width))
            .max_h(px((self.viewport_height - 120.).max(250.)))
            .p_3()
            .rounded_xl()
            .bg(t.bg)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_2()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if self.workspace_ui.view {
            panel = panel
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            self.button("workspace-back", "")
                                .child(icon("arrow-left.svg", 14.))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    if !s.workspace_ui.creating {
                                        s.workspace_ui.view = false;
                                        cx.notify()
                                    }
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(self.translated("workspace.create")),
                        ),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(t.muted)
                        .child(self.translated("workspace.name")),
                )
                .child(
                    div()
                        .px_2()
                        .border_1()
                        .border_color(t.border)
                        .rounded_md()
                        .child(self.workspace_ui.name.clone()),
                );
            let mut modes = div().flex().gap_1().p_1().rounded_lg().bg(t.panel);
            for (existing, key) in [
                (false, "workspace.newTrees"),
                (true, "workspace.existingTrees"),
            ] {
                modes = modes.child(
                    self.button(format!("workspace-mode-{existing}"), self.translated(key))
                        .flex_1()
                        .text_size(px(12.))
                        .when(existing == self.workspace_ui.existing, |d| d.bg(t.bg))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if !s.workspace_ui.creating {
                                s.workspace_ui.existing = existing;
                                cx.notify()
                            }
                        })),
                );
            }
            panel = panel.child(modes).child(
                div()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(t.muted)
                    .child(self.translated(if self.workspace_ui.existing {
                        "workspace.combineHint"
                    } else {
                        "workspace.parallelHint"
                    })),
            );
            let mut repos = div()
                .id("workspace-repositories")
                .max_h(px(224.))
                .overflow_y_scroll();
            for (index, repo) in self.workspace_repositories().into_iter().enumerate() {
                let key = repo["repoRoot"].as_str().unwrap_or("").to_string();
                let folder = PathBuf::from(&key)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let mut row = div()
                    .min_h(px(48.))
                    .py_2()
                    .border_b_1()
                    .border_color(t.border)
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(icon("folder.svg", 14.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .child(folder),
                    );
                if self.workspace_ui.existing {
                    let chosen = self
                        .workspace_ui
                        .choices
                        .get(&key)
                        .map(String::as_str)
                        .unwrap_or(repo["path"].as_str().unwrap_or(""));
                    let label = repo["checkouts"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|v| v["path"] == chosen)
                        .and_then(|v| v["branch"].as_str())
                        .map(str::to_string)
                        .unwrap_or_else(|| {
                            PathBuf::from(chosen)
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned()
                        });
                    let capture = key.clone();
                    row = row.child(
                        self.button(format!("workspace-checkout-{index}"), label)
                            .max_w(px(176.))
                            .truncate()
                            .text_size(px(12.))
                            .child(icon("chevron-down.svg", 10.))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.workspace_ui.checkout =
                                    if s.workspace_ui.checkout.as_ref() == Some(&capture) {
                                        None
                                    } else {
                                        Some(capture.clone())
                                    };
                                cx.notify()
                            })),
                    );
                    repos = repos.child(row);
                    if self.workspace_ui.checkout.as_ref() == Some(&key) {
                        for (i, tree) in repo["checkouts"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .enumerate()
                        {
                            let root = key.clone();
                            let path = tree["path"].as_str().unwrap_or("").to_string();
                            let label =
                                tree["branch"]
                                    .as_str()
                                    .map(str::to_string)
                                    .unwrap_or_else(|| {
                                        PathBuf::from(&path)
                                            .file_name()
                                            .unwrap_or_default()
                                            .to_string_lossy()
                                            .into_owned()
                                    });
                            repos = repos.child(
                                self.row(
                                    format!("checkout-option-{index}-{i}"),
                                    label,
                                    path == chosen,
                                )
                                .on_click(cx.listener(
                                    move |s, _, _, cx| {
                                        s.choose_workspace_checkout(root.clone(), path.clone(), cx)
                                    },
                                )),
                            );
                        }
                    }
                } else {
                    let name = self.workspace_ui.name.read(cx).text();
                    repos = repos.child(
                        row.child(
                            div()
                                .max_w(px(160.))
                                .truncate()
                                .text_size(px(12.))
                                .text_color(t.muted)
                                .child(if name.trim().is_empty() {
                                    self.translated("workspace.newTree")
                                } else {
                                    name
                                }),
                        ),
                    );
                }
            }
            panel = panel.child(repos);
            if !self.workspace_ui.existing {
                panel = panel.child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(t.muted)
                        .child(self.translated("workspace.creationNotice")),
                );
            }
            if let Some(error) = &self.workspace_ui.error {
                panel = panel.child(
                    div()
                        .text_size(px(12.))
                        .text_color(t.danger)
                        .child(error.clone()),
                );
            }
            panel = panel.child(
                div().flex().justify_end().child(
                    self.button(
                        "workspace-create",
                        self.translated(if self.workspace_ui.creating {
                            "workspace.creating"
                        } else {
                            "workspace.create"
                        }),
                    )
                    .bg(t.fg)
                    .text_color(t.bg)
                    .when(
                        self.workspace_ui.name.read(cx).text().trim().is_empty()
                            || self.workspace_ui.creating,
                        |d| d.opacity(0.5),
                    )
                    .on_click(cx.listener(|s, _, _, cx| s.create_workspace(cx))),
                ),
            );
        } else {
            panel = panel
                .child(
                    div()
                        .px_2()
                        .border_1()
                        .border_color(t.border)
                        .rounded_md()
                        .child(self.workspace_ui.query.clone()),
                )
                .child(
                    self.row(
                        "workspace-new",
                        self.translated("workspace.new"),
                        self.workspace_ui.index == 0,
                    )
                    .child(icon("plus.svg", 14.))
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.begin_workspace_create(cx);
                        w.focus(&s.workspace_ui.name.read(cx).focus);
                    })),
                );
            if self.workspace_ui.intro {
                panel = panel.child(
                    div()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(t.border)
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(self.translated("workspace.introTitle")),
                        )
                        .child(
                            div()
                                .mt_2()
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(t.muted)
                                .child(self.translated("workspace.introBody")),
                        )
                        .child(
                            div()
                                .mt_2()
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(t.muted)
                                .child(self.translated("workspace.introOptions")),
                        )
                        .child(
                            div()
                                .mt_2()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    self.button(
                                        "workspace-intro-done",
                                        self.translated("workspace.gotIt"),
                                    )
                                    .on_click(cx.listener(
                                        |s, _, _, cx| {
                                            s.workspace_ui.intro = false;
                                            cx.notify()
                                        },
                                    )),
                                )
                                .child(
                                    self.button(
                                        "workspace-intro-create",
                                        self.translated("workspace.create"),
                                    )
                                    .on_click(cx.listener(
                                        |s, _, w, cx| {
                                            s.begin_workspace_create(cx);
                                            w.focus(&s.workspace_ui.name.read(cx).focus);
                                        },
                                    )),
                                ),
                        ),
                );
            }
            let branch = self
                .workspace_ui
                .rows
                .iter()
                .find(|v| v["kind"] == "live")
                .and_then(|v| v["branch"].as_str())
                .unwrap_or("");
            panel = panel.child(
                self.row(
                    "workspace-local",
                    self.translated("workspace.local"),
                    !self.workspace_ui.selected.contains_key(&self.active),
                )
                .child(div().flex_1())
                .child(div().text_color(t.subtle).child(branch.to_string()))
                .on_click(cx.listener(|s, _, _, cx| s.select_workspace(None, cx))),
            );
            let mut saved = div()
                .id("workspace-saved")
                .max_h(px(240.))
                .overflow_y_scroll();
            for ws in self.workspace_choices(cx) {
                let id = ws["id"].as_str().unwrap_or("").to_string();
                let checked = self.workspace_ui.selected.get(&self.active) == Some(&id);
                saved = saved.child(
                    self.row(
                        format!("workspace-option-{id}"),
                        ws["name"].as_str().unwrap_or("").to_string(),
                        checked,
                    )
                    .child(div().flex_1())
                    .child(div().text_color(t.subtle).child(format!(
                        "{} {}",
                        ws["worktrees"].as_array().map(Vec::len).unwrap_or(0),
                        self.translated("workspace.repositories")
                    )))
                    .on_click(
                        cx.listener(move |s, _, _, cx| s.select_workspace(Some(id.clone()), cx)),
                    ),
                );
            }
            panel = panel.child(saved);
            if let Some(error) = &self.workspace_ui.error {
                panel = panel.child(
                    div()
                        .text_size(px(12.))
                        .text_color(t.danger)
                        .child(error.clone()),
                );
            }
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, _, cx| {
                        if !s.workspace_ui.creating {
                            s.workspace_ui.open = false;
                            cx.notify()
                        }
                    }),
                )
                .child(div().absolute().left(px(left)).bottom(px(60.)).child(panel))
                .into_any_element(),
        )
    }
    pub(crate) fn workspace_test_snapshot(&self) -> Value {
        json!({"active":self.active,"scope":self.workspace_ui.scope,"selected":self.workspace_ui.selected.get(&self.active),"open":self.workspace_ui.open,"creating":self.workspace_ui.creating,"createView":self.workspace_ui.view,"existing":self.workspace_ui.existing,"rows":self.workspace_ui.rows,"error":self.workspace_ui.error})
    }
}

impl Backchat {
    pub(super) fn workspace_menu_open(&self)->bool {self.workspace_ui.open && !self.workspace_ui.view && !self.workspace_ui.intro && self.active.starts_with("draft")}
    pub(super) fn workspace_menu_close(&mut self){self.workspace_ui.open=false;}
    pub(super) fn workspace_menu_entries(&self)->Vec<Value> {
        let selected=self.workspace_ui.selected.get(&self.active);
        let mut rows=vec![json!({"id":"new-workspace","value":"new-workspace","label":self.translated("workspace.new"),"keywords":[self.translated("workspace.new")],"icon":"plus.svg","pinned":true}),json!({"id":"local","value":"local","label":self.translated("workspace.local"),"keywords":[self.translated("workspace.local"),"main"],"checked":selected.is_none(),"icon":"branch.svg","separator":true,"trailing":self.workspace_ui.rows.iter().find(|v|v["kind"]=="live").and_then(|v|v["branch"].as_str()).unwrap_or("")})];
        let repos=self.workspace_repositories();
        for ws in &self.workspace_ui.rows {
            if !matches!(ws["kind"].as_str(),Some("managed"|"linked")) || !ws["worktrees"].as_array().is_some_and(|trees|trees.len()==repos.len() && repos.iter().all(|r|trees.iter().any(|t|t["repoRoot"]==r["repoRoot"]))) {continue;}
            rows.push(json!({"id":ws["id"],"value":ws["id"],"label":ws["name"],"keywords":[ws["name"],ws["branch"]],"checked":selected.is_some_and(|id|ws["id"]==*id),"icon":"branch.svg","trailing":format!("{} {}",ws["worktrees"].as_array().map_or(0,Vec::len),self.translated("workspace.repositories"))}));
        }
        rows
    }
    pub(super) fn select_workspace_menu_entry(&mut self,id:&str,w:&mut Window,cx:&mut Context<Self>) {
        if id=="new-workspace" {self.begin_workspace_create(cx);w.focus(&self.workspace_ui.name.read(cx).focus);}
        else {self.select_workspace((id!="local").then(||id.into()),cx);}
    }
}

impl Backchat {
    pub(super) fn open_workspace_menu_from_keyboard(&mut self,cx:&mut Context<Self>){self.workspace_ui.open=true;self.workspace_ui.intro=false;self.workspace_ui.view=false;cx.notify();}
}
