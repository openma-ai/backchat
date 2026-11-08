//! Native Projects.tsx, ProjectSettings and coordinator controls.
use super::*;
use backchat_core::{
    openma_account::OpenmaAccount,
    project_work::{ProjectWork, coordinator_config},
};
use std::{
    future::Future,
    sync::{Arc, mpsc},
    time::Instant,
};
enum ResultMessage {
    View(String, Result<Value, String>),
    Saved(String, Result<(), String>),
    Submitted(String, Result<(), String>),
    Deleted(Result<(), String>),
    Action(Result<(), String>),
    Catalog(Result<Value, String>),
}
pub(super) struct ProjectState {
    pub service: Option<Arc<ProjectWork>>,
    executor: Option<tokio::runtime::Runtime>,
    tx: mpsc::Sender<ResultMessage>,
    rx: mpsc::Receiver<ResultMessage>,
    pub route: Option<String>,
    settings: bool,
    view: Value,
    loading: bool,
    busy: bool,
    error: Option<String>,
    last_poll: Instant,
    editor: Option<&'static str>,
    section: &'static str,
    draft: Value,
    folders: Vec<String>,
    fields: HashMap<&'static str, Entity<TextInput>>,
    select: Option<String>,
    catalog: Value,
    icons: Value,
    panel: &'static str,
    worker: Option<String>,
    run: String,
    action: &'static str,
    repositories: Vec<(Entity<TextInput>, Entity<TextInput>)>,
    advanced: bool,
    expanded: HashSet<String>,
    uncertain: Option<(Value, String)>,
}
impl ProjectState {
    pub fn new(
        root: &std::path::Path,
        runtime: Option<backchat_core::runtime::RuntimeSender>,
        account: Option<Arc<OpenmaAccount>>,
        cx: &mut Context<Backchat>,
    ) -> Self {
        let (service, mut error) = match ProjectWork::shared(root, runtime.clone(), account) {
            Ok(s) => (Some(s), None),
            Err(e) => (None, Some(format!("Could not open projects: {e:#}"))),
        };
        if let (Some(runtime), Some(work)) = (runtime, service.as_ref()) {
            if let Err(e) = backchat_core::control_server::ControlServer::start(
                root.to_path_buf(),
                runtime,
                work.clone(),
            ) {
                error = Some(format!("Could not start local control server: {e:#}"));
            }
        }
        let executor = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .ok();
        let (tx, rx) = mpsc::channel();
        let mut fields = HashMap::new();
        for (key, hint, multi) in [
            ("name", "Project name", false),
            ("description", "What would you like to achieve?", true),
            (
                "instructions",
                "How should your agents approach this project?",
                true,
            ),
            ("context", "Background and knowledge", true),
            ("baseRef", "HEAD", false),
            ("search", "Search projects…", false),
            ("actionText", "What needs to happen?", true),
            ("workerId", "Worker ID", false),
            ("resourceName", "Resource name", false),
            ("resourceText", "Resource content", true),
            ("emoji", "Emoji", false),
        ] {
            let input = cx.new(|cx| TextInput::new(hint, multi, cx));
            cx.subscribe(&input, |_, _, _, cx| cx.notify()).detach();
            fields.insert(key, input);
        }
        let icons = std::fs::read(root.join("backchat-project-icons.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(json!({}));
        Self {
            service,
            executor,
            tx,
            rx,
            route: None,
            settings: false,
            view: Value::Null,
            loading: false,
            busy: false,
            error,
            last_poll: Instant::now(),
            editor: None,
            section: "general",
            draft: Value::Null,
            folders: vec![],
            fields,
            select: None,
            catalog: Value::Null,
            icons,
            panel: "conversation",
            worker: None,
            run: Uuid::new_v4().to_string(),
            action: "delegate",
            repositories: vec![],
            advanced: false,
            expanded: HashSet::new(),
            uncertain: None,
        }
    }
    pub fn apply_theme(&self, t: Theme, cx: &mut Context<Backchat>) {
        for input in self
            .fields
            .values()
            .chain(self.repositories.iter().flat_map(|(a, b)| [a, b]))
        {
            input.update(cx, |i, cx| {
                i.foreground = t.fg;
                i.hint = t.subtle;
                i.font_size = 12.;
                cx.notify()
            });
        }
    }
    fn input(&self, name: &str) -> Entity<TextInput> {
        self.fields.get(name).unwrap().clone()
    }
    fn text(&self, name: &str, cx: &App) -> String {
        self.fields[name].read(cx).text()
    }
    fn set(&self, name: &str, text: impl Into<SharedString>, cx: &mut Context<Backchat>) {
        self.fields[name].update(cx, |i, cx| i.set_text(text, cx));
    }
    fn spawn(&self, future: impl Future<Output = ResultMessage> + Send + 'static) {
        if let Some(rt) = &self.executor {
            let tx = self.tx.clone();
            rt.spawn(async move {
                let _ = tx.send(future.await);
            });
        }
    }
    fn load(&mut self) {
        let (Some(service), Some(id)) = (self.service.clone(), self.route.clone()) else {
            return;
        };
        self.loading = true;
        self.last_poll = Instant::now();
        self.spawn(async move {
            ResultMessage::View(
                id.clone(),
                service.view(&id).await.map_err(|e| e.to_string()),
            )
        });
    }
}
impl Backchat {
    pub(crate) fn project_test_snapshot(&self) -> Value {
        json!({"route":self.projects_ui.route,"settings":self.projects_ui.settings,"editor":self.projects_ui.editor,"busy":self.projects_ui.busy,"error":self.projects_ui.error,"view":self.projects_ui.view,"activeId":self.active,"projectCount":self.projects.len()})
    }

    pub(super) fn new_project(&mut self, cx: &mut Context<Self>) {
        self.projects_ui.editor = Some("create");
        self.projects_ui.draft = coordinator_config(&format!("proj-{}", Uuid::new_v4()), None);
        self.projects_ui.folders.clear();
        self.projects_ui.error = None;
        self.projects_ui.busy = false;
        self.projects_ui.set("name", "", cx);
        for field in ["description", "instructions", "context", "baseRef"] {
            self.projects_ui.set(field, "", cx);
        }
        self.projects_ui.repositories.clear();
        cx.notify();
    }
    pub(super) fn open_project(&mut self, id: String, w: &mut Window, cx: &mut Context<Self>) {
        self.detach_openma();
        self.projects_ui.route = Some(id.clone());
        self.projects_ui.settings = false;
        self.projects_ui.view = Value::Null;
        self.projects_ui.panel = "conversation";
        self.projects_ui.worker = None;
        self.projects_ui.run = Uuid::new_v4().to_string();
        self.projects_ui.error = None;
        self.projects_ui.load();
        self.active = format!("draft-project:{id}");
        if let Some(project) = self.projects.iter().find(|p| p.id == id) {
            if !project.primary_folder.is_empty() {
                self.cwd = PathBuf::from(&project.primary_folder);
            }
        }
        self.project = Some(id);
        self.page = Page::Projects;
        self.input.update(cx, |i, cx| {
            i.placeholder = "Message coordinator…".into();
            i.set_text("", cx)
        });
        w.focus(&self.input.read(cx).focus);
        cx.notify();
    }
    pub(in crate::app) fn open_project_settings(
        &mut self,
        id: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_project(id.clone(), w, cx);
        self.edit_project("settings", cx);
        self.page = Page::Settings(format!("project:{id}"));
        cx.notify();
    }
    pub(super) fn poll_projects(&mut self, cx: &mut Context<Self>) {
        while let Ok(result) = self.projects_ui.rx.try_recv() {
            match result {
                ResultMessage::View(id, result) => {
                    if self.projects_ui.route.as_deref() != Some(&id) {
                        continue;
                    }
                    self.projects_ui.loading = false;
                    match result {
                        Ok(view) => {
                            let first = self.projects_ui.view.is_null();
                            if first {
                                if let Some(run) = view["facts"]["events"]
                                    .as_array()
                                    .and_then(|a| a.last())
                                    .and_then(|v| v["payload"]["runId"].as_str())
                                {
                                    self.projects_ui.run = run.into();
                                }
                            }
                            self.projects_ui.view = view;
                            let run = &self.projects_ui.run;
                            let config = self.projects_ui.view["config"].clone();
                            let session = self.projects_ui.view["facts"]["sessions"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .rev()
                                .find(|s| {
                                    s["agentId"] == "coordinator"
                                        && (config["continuity"] != "per-run"
                                            || s["workThreadId"].as_str().is_some_and(|s| {
                                                s.contains(&format!(":run:{run}:"))
                                            }))
                                })
                                .and_then(|s| s["id"].as_str())
                                .map(String::from);
                            if let Some(id) = session {
                                if self.page == Page::Projects && !self.projects_ui.settings {
                                    self.active = id.clone();
                                    if !self.chats.contains_key(&id) {
                                        let mut c = Chat::default();
                                        if let Some(store) = &self.store {
                                            for row in store.load_history(&id).unwrap_or_default() {
                                                if let Ok(data) = serde_json::from_str(&row.data) {
                                                    replay_at(&mut c, &row.r#type, &data, row.ts)
                                                }
                                            }
                                        }
                                        self.chats.insert(id.clone(), c);
                                        self.command(Command::Snapshot { local_id: id });
                                    }
                                }
                            } else if self.page == Page::Projects {
                                self.active =
                                    format!("draft-project:{id}:{}", self.projects_ui.run);
                            }
                            if let Some(agent) = config["coordinatorAgent"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                            {
                                self.selected_agent = agent.into();
                            }
                            self.refresh();
                            if first && self.projects_ui.settings {
                                self.edit_project("settings", cx);
                            }
                        }
                        Err(error) => self.projects_ui.error = Some(error),
                    }
                }
                ResultMessage::Saved(id, result) => {
                    self.projects_ui.busy = false;
                    match result {
                        Ok(()) => {
                            self.projects_ui.editor = None;
                            self.projects_ui.route = Some(id);
                            self.projects_ui.load();
                            self.refresh();
                        }
                        Err(error) => self.projects_ui.error = Some(error),
                    }
                }
                ResultMessage::Submitted(text, result) => {
                    self.projects_ui.busy = false;
                    match result {
                        Ok(()) => {
                            self.projects_ui.uncertain = None;
                            self.projects_ui.editor = None;
                            self.projects_ui.load();
                            if self.input.read(cx).text() == text {
                                self.input.update(cx, |i, cx| i.set_text("", cx));
                                self.attachments.clear();
                            }
                        }
                        Err(error) => self.projects_ui.error = Some(error),
                    }
                }
                ResultMessage::Deleted(result) => {
                    self.projects_ui.busy = false;
                    match result {
                        Ok(()) => {
                            self.projects_ui.editor = None;
                            self.projects_ui.route = None;
                            self.projects_ui.settings = false;
                            self.refresh();
                        }
                        Err(e) => self.projects_ui.error = Some(e),
                    }
                }
                ResultMessage::Action(result) => {
                    self.projects_ui.busy = false;
                    if let Err(e) = result {
                        self.projects_ui.error = Some(e)
                    } else {
                        self.projects_ui.editor = None;
                        self.projects_ui.load();
                    }
                }
                ResultMessage::Catalog(result) => match result {
                    Ok(v) => self.projects_ui.catalog = v,
                    Err(e) => self.projects_ui.error = Some(e),
                },
            }
            cx.notify();
        }
        if self.page == Page::Projects
            && self.projects_ui.route.is_some()
            && !self.projects_ui.loading
            && self.projects_ui.last_poll.elapsed() > Duration::from_millis(1500)
        {
            self.projects_ui.load();
        }
    }
    pub(super) fn project_runtime_event(&mut self, event: &Event) {
        if let Event::TurnStarted {
            local_id, turn_id, ..
        } = event
        {
            if self
                .projects_ui
                .service
                .as_ref()
                .is_some_and(|s| s.descriptor(local_id).is_some())
            {
                if let Some(store) = &self.store {
                    if let Ok(history) = store.load_history(local_id) {
                        if let Some(text) = history
                            .iter()
                            .rev()
                            .filter(|r| r.r#type == "user_prompt")
                            .filter_map(|r| serde_json::from_str::<Value>(&r.data).ok())
                            .find(|v| v["turn_id"] == *turn_id)
                            .and_then(|v| v["text"].as_str().map(String::from))
                        {
                            let chat = self.chats.entry(local_id.clone()).or_default();
                            if !chat.projectors.contains_key(turn_id) {
                                begin_turn(chat, turn_id, &text, json!({}));
                            }
                        }
                    }
                }
            }
        }
    }
    pub(super) fn submit_project(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.page != Page::Projects
            || self.projects_ui.route.is_none()
            || self.projects_ui.settings
        {
            return false;
        }
        if self.projects_ui.busy {
            return true;
        }
        let text = self.input.read(cx).text();
        if text.trim().is_empty() && self.attachments.is_empty() {
            return true;
        }
        let mut command = json!({"projectId":self.projects_ui.route,"type":"message","text":text,"agentId":self.selected_agent});
        let overrides = self
            .composer_options()
            .iter()
            .filter_map(|o| {
                o["id"]
                    .as_str()
                    .map(|id| (id.to_string(), o["currentValue"].clone()))
            })
            .collect::<serde_json::Map<_, _>>();
        if !overrides.is_empty() {
            command["configOverrides"] = json!(overrides);
        }
        if self.projects_ui.view["config"]["continuity"] == "per-run" {
            command["runId"] = json!(self.projects_ui.run)
        }
        if !self.attachments.is_empty() {
            command["attachments"]=json!(self.attachments.iter().map(|p|json!({"id":Uuid::new_v4().to_string(),"name":p.file_name().unwrap_or_default().to_string_lossy(),"kind":if ["png","jpg","jpeg","gif","webp"].contains(&p.extension().unwrap_or_default().to_string_lossy().to_lowercase().as_str()){"image"}else{"file"},"path":p,"mimeType":"application/octet-stream"})).collect::<Vec<_>>());
        }
        self.deliver_project(command, text, cx);
        true
    }
    fn deliver_project(&mut self, mut command: Value, text: String, cx: &mut Context<Self>) {
        let Some(service) = self.projects_ui.service.clone() else {
            return;
        };
        let id = if let Some((old, id)) = &self.projects_ui.uncertain {
            if *old == command {
                id.clone()
            } else {
                Uuid::new_v4().to_string()
            }
        } else {
            Uuid::new_v4().to_string()
        };
        self.projects_ui.uncertain = Some((command.clone(), id.clone()));
        command["commandId"] = json!(id);
        self.projects_ui.busy = true;
        self.projects_ui.error = None;
        self.projects_ui.spawn(async move {
            ResultMessage::Submitted(
                text,
                service.submit(command).await.map_err(|e| e.to_string()),
            )
        });
        cx.notify();
    }
    fn edit_project(&mut self, mode: &'static str, cx: &mut Context<Self>) {
        let Some(id) = self.projects_ui.route.clone() else {
            return;
        };
        let project = self.projects.iter().find(|p| p.id == id).cloned();
        let Some(project) = project else { return };
        self.projects_ui.draft = coordinator_config(
            &id,
            self.projects_ui
                .view
                .get("config")
                .filter(|v| v.is_object()),
        );
        self.projects_ui.folders = project.source_folders.clone();
        self.projects_ui.set("name", project.name, cx);
        for field in ["description", "instructions", "context", "baseRef"] {
            let text = self.projects_ui.draft[field]
                .as_str()
                .unwrap_or_default()
                .to_string();
            self.projects_ui.set(field, text, cx);
        }
        self.projects_ui.repositories.clear();
        for repo in self.projects_ui.draft["repositories"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            self.add_repository(
                repo["url"].as_str().unwrap_or_default(),
                repo["baseRef"].as_str().unwrap_or_default(),
                cx,
            );
        }
        self.projects_ui.section = "general";
        self.projects_ui.error = None;
        self.projects_ui.select = None;
        if mode == "settings" {
            self.projects_ui.settings = true;
            self.projects_ui.editor = None
        } else {
            self.projects_ui.editor = Some(mode);
        }
        cx.notify();
    }
    fn add_repository(&mut self, url: &str, branch: &str, cx: &mut Context<Self>) {
        let a = cx.new(|cx| TextInput::new("https://github.com/owner/repo", false, cx));
        let b = cx.new(|cx| TextInput::new("Default branch", false, cx));
        a.update(cx, |i, cx| i.set_text(url.to_string(), cx));
        b.update(cx, |i, cx| i.set_text(branch.to_string(), cx));
        for input in [&a, &b] {
            cx.subscribe(input, |_, _, _, cx| cx.notify()).detach();
        }
        self.projects_ui.repositories.push((a, b));
        self.projects_ui.apply_theme(self.theme, cx);
    }
    fn save_project_form(&mut self, cx: &mut Context<Self>) {
        if self.projects_ui.busy {
            return;
        }
        let creating = self.projects_ui.editor == Some("create");
        if creating {
            self.projects_ui.settings = false;
            self.page = Page::Projects;
        }
        let id = self.projects_ui.draft["projectId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let name = self.projects_ui.text("name", cx).trim().to_string();
        let name = if creating && name.is_empty() {
            format!(
                "{} {}",
                self.tr("Project", "项目"),
                id.chars()
                    .rev()
                    .take(6)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect::<String>()
            )
        } else {
            name
        };
        if name.is_empty() {
            return;
        }
        let folders = self.projects_ui.folders.clone();
        if let Some(missing) = folders
            .iter()
            .find(|p| !std::path::Path::new(p).is_absolute() || !std::path::Path::new(p).exists())
        {
            self.projects_ui.error = Some(format!("Source directory does not exist: {missing}"));
            cx.notify();
            return;
        }
        let project = ProjectInput {
            id: id.clone(),
            name,
            source_folders: folders.clone(),
            primary_folder: folders.first().cloned(),
        };
        let Some(store) = &self.store else { return };
        if let Err(e) = store.save_project(&project) {
            self.projects_ui.error = Some(e.to_string());
            cx.notify();
            return;
        }
        let mut config = self.projects_ui.draft.clone();
        for key in ["description", "instructions", "context", "baseRef"] {
            config[key] = json!(self.projects_ui.text(key, cx));
        }
        if config["execution"]["kind"] == "cloud" {
            config["repositories"] = json!(
                self.projects_ui
                    .repositories
                    .iter()
                    .map(|(a, b)| json!({"url":a.read(cx).text(),"baseRef":b.read(cx).text()}))
                    .collect::<Vec<_>>()
            );
            if config["coordinatorEnvironment"]
                .as_str()
                .is_none_or(|s| s.is_empty())
                || config["workerEnvironment"]
                    .as_str()
                    .is_none_or(|s| s.is_empty())
            {
                self.projects_ui.section = "agents";
                self.projects_ui.error = Some("Choose an environment for both agents.".into());
                cx.notify();
                return;
            }
        }
        let general = self.projects_ui.settings && self.projects_ui.editor.is_none();
        if general
            || (creating
                && config["description"]
                    .as_str()
                    .is_none_or(|s| s.trim().is_empty()))
        {
            self.projects_ui.editor = None;
            self.projects_ui.route = Some(id);
            self.projects_ui.load();
            self.refresh();
            cx.notify();
            return;
        }
        let Some(service) = self.projects_ui.service.clone() else {
            return;
        };
        self.projects_ui.busy = true;
        self.projects_ui.spawn(async move {
            ResultMessage::Saved(
                id,
                service
                    .save(config)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
            )
        });
        cx.notify();
    }
    fn pick_project_folders(&mut self, cx: &mut Context<Self>) {
        let task = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Add source folders".into()),
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = task.await {
                let _ = weak.update(cx, |s, cx| {
                    for path in paths {
                        let path = path.display().to_string();
                        if !s.projects_ui.folders.contains(&path) {
                            s.projects_ui.folders.push(path);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }
    fn project_action(
        &mut self,
        action: &'static str,
        worker: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.projects_ui.action = action;
        self.projects_ui.worker = worker.clone();
        self.projects_ui
            .set("workerId", worker.unwrap_or_default(), cx);
        self.projects_ui.set("actionText", "", cx);
        self.projects_ui.editor = Some("action");
        self.projects_ui.error = None;
        cx.notify();
    }
    fn save_project_action(&mut self, cx: &mut Context<Self>) {
        let text = self.projects_ui.text("actionText", cx);
        let worker = self.projects_ui.text("workerId", cx);
        let mut command =
            json!({"projectId":self.projects_ui.route,"type":self.projects_ui.action,"text":text});
        if self.projects_ui.action != "complete" {
            command["workerId"] = json!(worker)
        }
        if self.projects_ui.view["config"]["continuity"] == "per-run" {
            command["runId"] = json!(self.projects_ui.run)
        }
        self.deliver_project(command, String::new(), cx);
    }
    fn set_project_goal(&mut self, thread: String, status: &'static str, cx: &mut Context<Self>) {
        let Some(service) = self.projects_ui.service.clone() else {
            return;
        };
        let input =
            json!({"projectId":self.projects_ui.route,"workThreadId":thread,"status":status});
        self.projects_ui.busy = true;
        self.projects_ui.spawn(async move {
            ResultMessage::Action(
                service
                    .goal(input)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
            )
        });
        cx.notify();
    }
    fn save_project_resource(&mut self, remove: Option<String>, cx: &mut Context<Self>) {
        let Some(service) = self.projects_ui.service.clone() else {
            return;
        };
        let mut config = self.projects_ui.view["config"].clone();
        let Some(resources) = config["resources"].as_array_mut() else {
            return;
        };
        if let Some(id) = remove {
            resources.retain(|r| r["id"] != id)
        } else {
            let name = self.projects_ui.text("resourceName", cx);
            let text = self.projects_ui.text("resourceText", cx);
            if name.trim().is_empty() {
                return;
            }
            resources.push(json!({"id":Uuid::new_v4().to_string(),"name":name.trim(),"text":text}));
        }
        self.projects_ui.busy = true;
        self.projects_ui.spawn(async move {
            ResultMessage::Action(
                service
                    .save(config)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
            )
        });
        cx.notify();
    }
    fn project_field(&self, label: &str, field: &str, multi: bool) -> Div {
        self.project_input(label, self.projects_ui.input(field), multi)
    }
    fn project_input(&self, label: &str, input: Entity<TextInput>, multi: bool) -> Div {
        div()
            .w_full()
            .min_w_0()
            .child(
                div()
                    .mb_2()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(label.to_string()),
            )
            .child(
                div()
                    .px_3()
                    .py_1()
                    .min_h(px(if multi { 70. } else { 34. }))
                    .border_1()
                    .border_color(self.theme.border)
                    .rounded_lg()
                    .bg(self.theme.bg)
                    .child(input),
            )
    }
    fn project_folders(&self, cx: &Context<Self>) -> Div {
        let mut list = div().w_full().rounded_lg().bg(self.theme.panel);
        if self.projects_ui.folders.is_empty() {
            return list.child(
                self.button(
                    "project-folder-empty",
                    self.tr("＋  Add folders", "＋  添加文件夹"),
                )
                .w_full()
                .min_h(px(112.))
                .on_click(cx.listener(|s, _, _, cx| s.pick_project_folders(cx))),
            );
        }
        for (index, path) in self.projects_ui.folders.iter().enumerate() {
            let primary = path.clone();
            let remove = path.clone();
            let name = std::path::Path::new(path)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let mut row = div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .min_h(px(44.))
                .border_b_1()
                .border_color(self.theme.border)
                .child(icon("folder-closed.svg", 14.).text_color(self.theme.muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(13.)).truncate().child(name))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(self.theme.subtle)
                                .truncate()
                                .child(path.clone()),
                        ),
                );
            if index == 0 {
                row = row.child(
                    div()
                        .text_size(px(11.))
                        .text_color(self.theme.muted)
                        .child(self.tr("★ Primary", "★ 主要")),
                )
            } else {
                row = row.child(
                    self.button(
                        format!("project-folder-primary-{index}"),
                        self.tr("Make primary", "设为主要"),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.projects_ui.folders.retain(|p| p != &primary);
                        s.projects_ui.folders.insert(0, primary.clone());
                        cx.notify()
                    })),
                )
            }
            list = list.child(
                row.child(
                    self.button(format!("project-folder-remove-{index}"), "×")
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.projects_ui.folders.retain(|p| p != &remove);
                            cx.notify()
                        })),
                ),
            );
        }
        list.child(
            self.button(
                "project-folder-add",
                self.tr("＋  Add more folders", "＋  添加更多文件夹"),
            )
            .w_full()
            .on_click(cx.listener(|s, _, _, cx| s.pick_project_folders(cx))),
        )
    }
    pub(in crate::app) fn project_identity(&self, project: &ProjectInfo, size: f32) -> AnyElement {
        use gpui::StyledImage;
        let choice = &self.projects_ui.icons[&project.id];
        if choice["kind"] == "emoji" {
            if let Some(emoji) = choice["emoji"]
                .as_str()
                .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 16)
            {
                return div()
                    .size(px(size))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(14.))
                    .child(emoji.to_owned())
                    .into_any_element();
            }
        }
        if choice["kind"] == "icon" {
            let asset = match choice["glyph"].as_str().unwrap_or("") {
                "box" => Some("projects.svg"),
                "folder" => Some("folder-closed.svg"),
                "star" => Some("star.svg"),
                "cloud" => Some("cloud.svg"),
                "terminal" => Some("terminal.svg"),
                "database" => Some("database.svg"),
                "plugin" => Some("plugin.svg"),
                "book" => Some("book.svg"),
                "camera" => Some("camera.svg"),
                "palette" => Some("palette.svg"),
                "branch" => Some("branch.svg"),
                "chat" => Some("chat.svg"),
                _ => None,
            };
            if let (Some(asset), Some(color)) = (
                asset,
                choice["color"].as_str().and_then(crate::theme::parse_color),
            ) {
                return icon(asset, size).text_color(color).into_any_element();
            }
        }
        let name = if !project.name.is_empty() {
            project.name.clone()
        } else {
            PathBuf::from(&project.primary_folder)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into()
        };
        let initial = name
            .chars()
            .find(|c| c.is_alphanumeric())
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        let mut hash = 2166136261_u32;
        for c in project.id.chars() {
            let mut units = [0_u16; 2];
            hash = (hash ^ c.encode_utf16(&mut units)[0] as u32).wrapping_mul(16777619);
        }
        let hue = [30., 70., 145., 195., 250., 290., 340.][hash as usize % 7];
        let tint = crate::theme::oklch(
            if self.theme.dark { 0.78 } else { 0.56 },
            if self.theme.dark { 0.08 } else { 0.1 },
            hue,
        );
        let background = crate::theme::alpha(tint, if self.theme.dark { 0.20 } else { 0.16 });
        let fallback = move || {
            div()
                .size(px(size))
                .flex_shrink_0()
                .rounded(px(4.))
                .bg(background)
                .text_color(tint)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(9.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(initial.clone())
                .into_any_element()
        };
        let root = if project.primary_folder.is_empty() {
            project.source_folders.first().cloned().unwrap_or_default()
        } else {
            project.primary_folder.clone()
        };
        if !root.is_empty() {
            if let Some(url) = backchat_core::repository_image::RepositoryImages::shared(&self.root)
                .peek(std::path::Path::new(&root))
            {
                return img(SharedString::from(url))
                    .size(px(size))
                    .rounded(px(4.))
                    .object_fit(ObjectFit::Cover)
                    .with_fallback(fallback)
                    .into_any_element();
            }
        }
        fallback()
    }
    pub(super) fn render_projects(&self, cx: &Context<Self>) -> Div {
        if self.projects_ui.settings {
            return self.render_project_settings(cx);
        }
        if self.projects_ui.route.is_some() {
            return self.render_project_workspace(cx);
        }
        let query = self.projects_ui.text("search", cx).to_lowercase();
        let mut cards = div().w_full().flex().flex_wrap().gap_4();
        for p in self
            .projects
            .iter()
            .filter(|p| p.name.to_lowercase().contains(&query))
        {
            let id = p.id.clone();
            let date = chrono::DateTime::from_timestamp_millis(p.updated_at)
                .map(|d| d.format("%m/%d/%Y").to_string())
                .unwrap_or_default();
            cards = cards.child(
                div()
                    .id(ElementId::Name(format!("project-card-{id}").into()))
                    .w(if self.viewport_width > 850. {
                        relative(0.48)
                    } else {
                        relative(1.)
                    })
                    .min_w_0()
                    .p_6()
                    .border_1()
                    .border_color(self.theme.border)
                    .rounded(px(14.))
                    .cursor_pointer()
                    .hover(|d| d.bg(self.theme.panel))
                    .child(self.project_identity(p, 20.))
                    .child(
                        div()
                            .mt_4()
                            .mb_2()
                            .text_size(px(17.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(p.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(self.theme.muted)
                            .truncate()
                            .child(if p.primary_folder.is_empty() {
                                "Conversations and project knowledge".into()
                            } else {
                                p.primary_folder.clone()
                            }),
                    )
                    .child(
                        div()
                            .mt_5()
                            .text_size(px(11.))
                            .text_color(self.theme.subtle)
                            .child(format!("Updated {date}")),
                    )
                    .on_click(cx.listener(move |s, _, w, cx| s.open_project(id.clone(), w, cx))),
            );
        }
        let mut body = div()
            .w_full()
            .max_w(px(1000.))
            .mx_auto()
            .px(px(40.))
            .py(px(58.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_6()
                    .mb_8()
                    .child(
                        div()
                            .child(
                                div()
                                    .text_size(px(28.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .mb_2()
                                    .child("Projects"),
                            )
                            .child(
                                div().text_color(self.theme.muted).text_size(px(13.)).child(
                                    "Keep your conversations, knowledge, and work together.",
                                ),
                            ),
                    )
                    .child(
                        self.button("project-new", "＋  New project")
                            .bg(self.theme.fg)
                            .text_color(self.theme.bg)
                            .on_click(cx.listener(|s, _, _, cx| s.new_project(cx))),
                    ),
            )
            .child(
                div()
                    .max_w(px(360.))
                    .mb_6()
                    .child(self.project_field("", "search", false)),
            )
            .child(cards);
        if self.projects.is_empty() {
            body=body.child(div().py(px(60.)).flex().flex_col().items_center().gap_4().child(icon("folder-closed.svg",36.).text_color(self.theme.muted)).child(div().text_size(px(20.)).font_weight(FontWeight::MEDIUM).child("A place for work that continues")).child(div().max_w(px(430.)).text_center().text_color(self.theme.muted).child("Create a project, add what your agents should know, and start a conversation.")).child(self.button("project-first","Create your first project").border_1().border_color(self.theme.border).on_click(cx.listener(|s,_,_,cx|s.new_project(cx)))))
        } else if !self
            .projects
            .iter()
            .any(|p| p.name.to_lowercase().contains(&query))
        {
            body = body.child(
                div()
                    .py_8()
                    .text_color(self.theme.muted)
                    .child(format!("No projects match “{query}”.")),
            )
        }
        div().flex_1().h_full().child(
            div()
                .id("projects-index")
                .h_full()
                .overflow_y_scroll()
                .child(body),
        )
    }
    fn project_goal_bar(&self, goal: &Value, cx: &Context<Self>) -> Div {
        let status = goal["status"].as_str().unwrap_or("");
        let label = match status {
            "active" => "In progress",
            "paused" => "Paused",
            "blocked" => "Blocked",
            "usage_limited" => "Limit reached",
            "budget_limited" => "Budget reached",
            "complete" => "Complete",
            _ => status,
        };
        let thread = goal["workThreadId"].as_str().unwrap_or("").to_string();
        let mut bar =
            div()
                .mx_4()
                .my_2()
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(self.theme.border)
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(12.))
                                .truncate()
                                .child(goal["objective"].as_str().unwrap_or("").to_string()),
                        )
                        .child(div().text_size(px(11.)).text_color(self.theme.muted).child(
                            format!(
                                "{label} · {}s{}",
                                goal["timeUsedSeconds"].as_f64().unwrap_or(0.).round(),
                                goal["tokenBudget"]
                                    .as_u64()
                                    .map(|budget| format!(
                                        " · {}/{budget} tokens",
                                        goal["tokensUsed"].as_u64().unwrap_or(0)
                                    ))
                                    .unwrap_or_default()
                            ),
                        )),
                );
        if status == "active" {
            bar = bar.child(self.button("project-pause-goal", "Ⅱ  Pause").on_click(
                cx.listener(move |s, _, _, cx| s.set_project_goal(thread.clone(), "paused", cx)),
            ))
        } else if ["paused", "blocked", "usage_limited"].contains(&status) {
            bar = bar.child(self.button("project-resume-goal", "▷  Resume").on_click(
                cx.listener(move |s, _, _, cx| s.set_project_goal(thread.clone(), "active", cx)),
            ))
        }
        bar
    }
    fn render_project_workspace(&self, cx: &Context<Self>) -> Div {
        let state = &self.projects_ui;
        let project = &state.view["project"];
        let mut root = div().flex_1().min_w_0().h_full().flex().flex_col();
        let header = div()
            .h(px(self.layout().shell.header_height))
            .px_4()
            .flex()
            .items_center()
            .gap_2()
            .child(
                self.button("project-back", "←")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.projects_ui.route = None;
                        s.project = None;
                        cx.notify()
                    })),
            )
            .child(
                self.button(
                    "project-settings-title",
                    project["name"].as_str().unwrap_or("Project").to_string(),
                )
                .flex_1()
                .justify_start()
                .child(self.project_identity(
                    &serde_json::from_value(project.clone()).unwrap_or_default(),
                    16.,
                ))
                .on_click(cx.listener(|s, _, _, cx| s.edit_project("settings", cx))),
            )
            .child(
                self.button("project-tasks", "☷  Tasks")
                    .when(state.panel != "conversation", |d| d.bg(self.theme.panel))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.projects_ui.worker = None;
                        s.projects_ui.panel = if s.projects_ui.panel == "conversation" {
                            "workers"
                        } else {
                            "conversation"
                        };
                        cx.notify()
                    })),
            )
            .child(
                self.button("project-settings", "⚙")
                    .on_click(cx.listener(|s, _, _, cx| s.edit_project("settings", cx))),
            );
        root = root.child(header);
        if state.loading && state.view.is_null() {
            return root.child(
                div()
                    .p_6()
                    .text_color(self.theme.muted)
                    .child("Opening project…"),
            );
        }
        let mut main = div().flex_1().min_w_0().flex().flex_col();
        if state.view["config"]["continuity"] == "per-run" {
            main = main.child(
                div()
                    .px_4()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        self.button(
                            "project-run",
                            format!("Run · {} ▾", state.run.chars().take(8).collect::<String>()),
                        )
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.projects_ui.select = Some("run".into());
                            cx.notify()
                        })),
                    )
                    .child(
                        self.button("project-new-run", "＋ New run")
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.projects_ui.run = Uuid::new_v4().to_string();
                                s.active = format!(
                                    "draft-project:{}:{}",
                                    s.projects_ui.route.as_deref().unwrap_or(""),
                                    s.projects_ui.run
                                );
                                s.input.update(cx, |i, cx| i.set_text("", cx));
                                s.projects_ui.load();
                                cx.notify()
                            })),
                    ),
            );
        }
        if let Some(goal) = state.view["facts"]["goals"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|g| {
                g["workThreadId"].as_str().is_some_and(|t| {
                    t.ends_with(":coordinator")
                        && (state.view["config"]["continuity"] != "per-run"
                            || t.contains(&format!(":run:{}:", state.run)))
                })
            })
        {
            main = main.child(self.project_goal_bar(goal, cx));
        }
        let mut transcript = div()
            .id("project-transcript")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px_4();
        if let Some(chat) = self
            .chats
            .get(&self.active)
            .filter(|c| !c.messages.is_empty())
        {
            let mut messages = div()
                .max_w(px(768.))
                .mx_auto()
                .w_full()
                .py_4()
                .flex()
                .flex_col()
                .gap_4();
            for (i, m) in chat.messages.iter().enumerate() {
                messages = messages.child(self.message(i, m, cx));
            }
            if chat.running || chat.starting {
                messages = messages.child(
                    div()
                        .text_color(self.theme.subtle)
                        .text_size(px(12.))
                        .child(if chat.starting {
                            "Starting…"
                        } else {
                            "Working…"
                        }),
                );
            }
            if let Some(error) = &chat.error {
                messages = messages.child(
                    div()
                        .text_size(px(12.))
                        .text_color(self.theme.danger)
                        .child(error.clone()),
                );
            }
            transcript = transcript.child(messages);
        } else {
            transcript = transcript.child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_4()
                    .child(
                        div()
                            .text_size(px(24.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(project["name"].as_str().unwrap_or("Project").to_string()),
                    )
                    .child(
                        div()
                            .max_w(px(500.))
                            .text_center()
                            .text_color(self.theme.muted)
                            .child(
                                state.view["config"]["description"]
                                    .as_str()
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("What would you like to work on?")
                                    .to_string(),
                            ),
                    ),
            );
        }
        main = main.child(transcript).child(self.composer(cx));
        if let Some(error) = state.error.as_deref().or(state.view["error"].as_str()) {
            main = main.child(
                div()
                    .px_4()
                    .pb_3()
                    .text_size(px(12.))
                    .text_color(self.theme.danger)
                    .child(error.to_string()),
            );
        }
        let mut columns = div().flex_1().min_h_0().flex().child(main);
        if state.panel != "conversation" {
            columns = columns.child(self.render_project_panel(cx));
        }
        root.child(columns)
    }
    pub(in crate::app) fn render_project_settings(&self, cx: &Context<Self>) -> Div {
        let name = self.projects_ui.view["project"]["name"]
            .as_str()
            .unwrap_or("Project")
            .to_string();
        let mut body = div()
            .max_w(px(800.))
            .mx_auto()
            .w_full()
            .px_8()
            .py(px(52.))
            .flex()
            .flex_col()
            .gap_6()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_start()
                    .child(
                        div()
                            .child(
                                div()
                                    .text_size(px(24.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.tr("Project settings", "项目设置")),
                            )
                            .child(
                                self.button("project-settings-back", format!("← {name}"))
                                    .text_color(self.theme.muted)
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.projects_ui.settings = false;
                                        cx.notify()
                                    })),
                            ),
                    )
                    .child(
                        self.button(
                            "project-settings-save",
                            if self.projects_ui.busy {
                                "Saving…"
                            } else {
                                "Save"
                            },
                        )
                        .bg(self.theme.fg)
                        .text_color(self.theme.bg)
                        .on_click(cx.listener(|s, _, _, cx| s.save_project_form(cx))),
                    ),
            );
        body=body.child(div().child(self.section(self.tr("General","常规"))).child(div().p_4().rounded_lg().border_1().border_color(self.theme.border).flex().items_end().gap_3().child(self.button("project-icon","").child(self.project_identity(&serde_json::from_value(self.projects_ui.view["project"].clone()).unwrap_or_default(),24.)).on_click(cx.listener(|s,_,_,cx|{s.projects_ui.editor=Some("icon");s.projects_ui.draft["icon"]=s.projects_ui.icons[s.projects_ui.route.as_deref().unwrap_or("")].clone();cx.notify()}))).child(div().flex_1().child(self.project_field(self.tr("Project name","项目名称"),"name",false))))).child(div().child(self.section(self.tr("Folders","文件夹"))).child(self.project_folders(cx))).child(div().child(self.section(self.tr("Execution","执行"))).child(div().p_4().border_1().border_color(self.theme.border).rounded_lg().flex().items_center().gap_3().child(div().flex_1().text_size(px(12.)).text_color(self.theme.muted).child("Configure your coordinator, worker agents, and project knowledge.")).child(self.button("project-configure","Configure").border_1().border_color(self.theme.border).on_click(cx.listener(|s,_,_,cx|s.edit_project("coordinator",cx))))));
        if let Some(e) = &self.projects_ui.error {
            body = body.child(div().text_color(self.theme.danger).child(e.clone()));
        }
        div().flex_1().h_full().child(
            div()
                .id("project-settings-scroll")
                .h_full()
                .overflow_y_scroll()
                .child(body),
        )
    }
    fn render_project_panel(&self, cx: &Context<Self>) -> Div {
        let state = &self.projects_ui;
        let view = &state.view;
        let config = &view["config"];
        let mut panel = div()
            .w(px(360.))
            .min_w(px(280.))
            .max_w(relative(0.48))
            .h_full()
            .border_l_1()
            .border_color(self.theme.border)
            .flex()
            .flex_col();
        let mut heading = div().h(px(48.)).px_3().flex().items_center().gap_1();
        if state.worker.is_some() && state.panel == "workers" {
            heading = heading.child(self.button("project-worker-back", "← Threads").on_click(
                cx.listener(|s, _, _, cx| {
                    s.projects_ui.worker = None;
                    cx.notify()
                }),
            ));
        } else {
            for (key, label) in [
                ("workers", "Threads"),
                ("overview", "Library"),
                ("activity", "Activity"),
            ] {
                heading = heading.child(
                    self.button(format!("project-panel-{key}"), label)
                        .when(state.panel == key, |d| d.bg(self.theme.panel))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.projects_ui.panel = key;
                            s.projects_ui.worker = None;
                            cx.notify()
                        })),
                );
            }
        }
        panel =
            panel.child(
                heading.child(div().flex_1()).child(
                    self.button("project-panel-close", "×")
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.projects_ui.panel = "conversation";
                            cx.notify()
                        })),
                ),
            );
        let mut content = div()
            .id("project-panel-content")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_4();
        if state.panel == "overview" {
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Project knowledge"),
                    )
                    .child(
                        self.button("project-knowledge-edit", "✎")
                            .on_click(cx.listener(|s, _, _, cx| s.edit_project("settings", cx))),
                    ),
            );
            for (key, label, empty) in [
                ("instructions", "Instructions", "No instructions yet."),
                ("context", "Context", "No additional context."),
            ] {
                content = content.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(label),
                        )
                        .when(key == "context", |d| {
                            d.child(
                                div().text_size(px(12.)).text_color(self.theme.muted).child(
                                    config["description"].as_str().unwrap_or("").to_string(),
                                ),
                            )
                        })
                        .child(
                            div().text_size(px(12.)).text_color(self.theme.muted).child(
                                config[key]
                                    .as_str()
                                    .filter(|v| !v.is_empty())
                                    .unwrap_or(empty)
                                    .to_string(),
                            ),
                        ),
                );
            }
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child("Resources")
                    .when(config.is_object(), |d| {
                        d.child(
                            self.button("project-resource-add", "＋")
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.projects_ui.set("resourceName", "", cx);
                                    s.projects_ui.set("resourceText", "", cx);
                                    s.projects_ui.editor = Some("resource");
                                    cx.notify()
                                })),
                        )
                    }),
            );
            for resource in config["resources"].as_array().into_iter().flatten() {
                let id = resource["id"].as_str().unwrap_or("").to_string();
                let toggle = id.clone();
                let key = format!("resource:{id}");
                let expanded = state.expanded.contains(&key);
                let mut row = div()
                    .border_1()
                    .border_color(self.theme.border)
                    .rounded_lg()
                    .p_2()
                    .child(
                        self.button(
                            format!("project-resource-{id}"),
                            format!(
                                "{}  {}",
                                if expanded { "▾" } else { "▸" },
                                resource["name"].as_str().unwrap_or("Resource")
                            ),
                        )
                        .w_full()
                        .justify_start()
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if !s.projects_ui.expanded.remove(&key) {
                                s.projects_ui.expanded.insert(key.clone());
                            }
                            cx.notify()
                        })),
                    );
                if expanded {
                    row = row
                        .child(
                            div()
                                .p_2()
                                .text_size(px(12.))
                                .child(resource["text"].as_str().unwrap_or("").to_string()),
                        )
                        .child(
                            self.button(format!("project-resource-remove-{id}"), "× Remove")
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.save_project_resource(Some(toggle.clone()), cx)
                                })),
                        );
                }
                content = content.child(row);
            }
            if config["resources"].as_array().is_none_or(Vec::is_empty) {
                content = content.child(
                    div()
                        .text_color(self.theme.muted)
                        .text_size(px(12.))
                        .child("No resources yet."),
                );
            }
            content = content.child(
                div()
                    .pt_3()
                    .border_t_1()
                    .border_color(self.theme.border)
                    .child(self.section("Agents"))
                    .child(div().text_size(px(12.)).child(format!(
                            "Coordinator   {}",
                            config["coordinatorAgent"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .unwrap_or("Not configured")
                        )))
                    .child(div().mt_2().text_size(px(12.)).child(format!(
                            "Workers       {}",
                            config["workerAgent"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .unwrap_or("Not configured")
                        ))),
            );
        } else if state.panel == "activity" {
            let events: Vec<_> = view["facts"]["events"]
                .as_array()
                .into_iter()
                .flatten()
                .rev()
                .collect();
            if events.is_empty() {
                content = content.child(
                    div()
                        .text_color(self.theme.muted)
                        .child("Project activity will appear here."),
                );
            }
            for event in events {
                let id = event["id"].as_str().unwrap_or("").to_string();
                let key = format!("event:{id}");
                let expanded = state.expanded.contains(&key);
                let mut row = div()
                    .border_b_1()
                    .border_color(self.theme.border)
                    .pb_3()
                    .child(
                        self.button(
                            format!("project-event-{id}"),
                            format!(
                                "{}  {}",
                                if expanded { "▾" } else { "▸" },
                                event["type"].as_str().unwrap_or("Event")
                            ),
                        )
                        .justify_start()
                        .w_full()
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if !s.projects_ui.expanded.remove(&key) {
                                s.projects_ui.expanded.insert(key.clone());
                            }
                            cx.notify()
                        })),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(self.theme.subtle)
                            .child(
                                event["receivedAt"]
                                    .as_str()
                                    .or(event["createdAt"].as_str())
                                    .unwrap_or("")
                                    .to_string(),
                            ),
                    );
                if expanded {
                    row = row.child(div().text_size(px(11.)).font_family("Menlo").child(
                        serde_json::to_string_pretty(&event["payload"]).unwrap_or_default(),
                    ));
                }
                content = content.child(row);
            }
        } else if let Some(worker) = &state.worker {
            let thread_sessions: Vec<_> = project_sessions(view, &state.run)
                .into_iter()
                .filter(|s| {
                    s["workThreadId"].as_str().is_some_and(|s| {
                        s.split_once(":worker:").is_some_and(|(_, id)| id == worker)
                    })
                })
                .collect();
            let ids: HashSet<_> = thread_sessions
                .iter()
                .filter_map(|s| s["id"].as_str())
                .collect();
            content = content.child(div().font_weight(FontWeight::MEDIUM).child(worker.clone()));
            if let Some(goal) = view["facts"]["goals"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|g| {
                    thread_sessions
                        .iter()
                        .any(|s| s["workThreadId"] == g["workThreadId"])
                })
            {
                content = content.child(self.project_goal_bar(goal, cx));
            }
            let turns: Vec<_> = view["facts"]["turns"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|t| t["sessionId"].as_str().is_some_and(|id| ids.contains(id)))
                .collect();
            for (i, turn) in turns.iter().enumerate() {
                let trigger = view["facts"]["events"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|e| e["id"] == turn["triggerEventId"]);
                let text = trigger
                    .and_then(|e| e["payload"]["text"].as_str())
                    .unwrap_or("");
                if !text.is_empty() {
                    content = content.child(
                        div()
                            .p_3()
                            .bg(self.theme.panel)
                            .rounded_lg()
                            .text_size(px(12.))
                            .child(text.to_string()),
                    );
                }
                let mut projector = TurnProjector::new();
                for event in view["facts"]["agentEvents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|e| e["turn_id"] == turn["id"])
                {
                    projector.apply(event.clone());
                }
                let message = Message {
                    kind: "projection".into(),
                    key: turn["id"].as_str().unwrap_or("").into(),
                    detail: projector.snapshot(),
                    ..Default::default()
                };
                content = content.child(self.message(i, &message, cx));
            }
            let worker = worker.clone();
            content = content.child(
                self.button("project-worker-steer", "Message worker…")
                    .border_1()
                    .border_color(self.theme.border)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.project_action("steer", Some(worker.clone()), cx)
                    })),
            );
        } else {
            let workers: Vec<_> = project_sessions(view, &state.run)
                .into_iter()
                .filter(|s| s["agentId"] == "worker")
                .collect();
            content =
                content.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_size(px(12.)).text_color(self.theme.muted).child(
                            format!(
                                "{} threads",
                                workers.len()
                                    + view["external_tasks"].as_array().map(Vec::len).unwrap_or(0)
                            ),
                        ))
                        .child(self.button("project-delegate", "＋ Delegate").on_click(
                            cx.listener(|s, _, _, cx| s.project_action("delegate", None, cx)),
                        )),
                );
            if workers.is_empty() && view["external_tasks"].as_array().is_none_or(Vec::is_empty) {
                content = content.child(
                    div()
                        .py_8()
                        .text_center()
                        .text_color(self.theme.muted)
                        .child("Workers will appear here when your coordinator delegates work."),
                );
            }
            for (status, label) in [
                ("running", "Working"),
                ("queued", "Queued"),
                ("failed", "Failed"),
                ("completed", "Completed"),
                ("cancelled", "Cancelled"),
                ("other", "No turns yet"),
            ] {
                let group: Vec<_> = workers
                    .iter()
                    .filter(|s| {
                        last_turn(view, s["id"].as_str().unwrap_or(""))["state"]
                            .as_str()
                            .unwrap_or("other")
                            == status
                    })
                    .collect();
                if group.is_empty() {
                    continue;
                }
                content = content.child(
                    div()
                        .text_size(px(11.))
                        .text_color(self.theme.subtle)
                        .child(format!("{label}  {}", group.len())),
                );
                for s in group {
                    let worker = s["workThreadId"]
                        .as_str()
                        .unwrap_or("")
                        .split_once(":worker:")
                        .map(|(_, id)| id)
                        .unwrap_or("")
                        .to_string();
                    let open = worker.clone();
                    let steer = worker.clone();
                    let cancel = worker.clone();
                    let last = last_turn(view, s["id"].as_str().unwrap_or(""));
                    let workspace = view["workspaces"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|w| w["workThreadId"] == s["workThreadId"]);
                    let mut card = div()
                        .p_3()
                        .border_1()
                        .border_color(self.theme.border)
                        .rounded_lg()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            self.button(format!("project-worker-{worker}"), worker.clone())
                                .justify_start()
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.projects_ui.worker = Some(open.clone());
                                    cx.notify()
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(self.theme.subtle)
                                .child("Built-in coordinator"),
                        )
                        .child(
                            div().text_size(px(12.)).text_color(self.theme.muted).child(
                                project_response(view, &last["id"])
                                    .chars()
                                    .take(160)
                                    .collect::<String>(),
                            ),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(self.theme.subtle)
                                .child(format!(
                                    "{} · {}",
                                    last["state"].as_str().unwrap_or("idle"),
                                    s["lastUsedAt"].as_str().unwrap_or("")
                                )),
                        );
                    if let Some(location) = workspace.map(|w| &w["location"]) {
                        card = card
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(self.theme.subtle)
                                    .child(location["cwd"].as_str().unwrap_or("").to_string()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(self.theme.subtle)
                                    .child(location["branch"].as_str().unwrap_or("").to_string()),
                            );
                    }
                    let mut controls = div().flex().gap_1().child(
                        self.button(format!("project-steer-{worker}"), "Steer")
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.project_action("steer", Some(steer.clone()), cx)
                            })),
                    );
                    if ["running", "queued"].contains(&status) {
                        controls=controls.child(self.button(format!("project-cancel-{worker}"),"Cancel").on_click(cx.listener(move|s,_,_,cx|{s.projects_ui.action="cancel";let mut command=json!({"projectId":s.projects_ui.route,"type":"cancel","workerId":cancel,"text":"Cancelled by user"});if s.projects_ui.view["config"]["continuity"]=="per-run"{command["runId"]=json!(s.projects_ui.run);}s.deliver_project(command,String::new(),cx)})));
                    }
                    content = content.child(card.child(controls));
                }
            }
            for task in view["external_tasks"].as_array().into_iter().flatten() {
                let task = task.clone();
                let id = task["id"]
                    .as_str()
                    .or(task["task_id"].as_str())
                    .unwrap_or("")
                    .to_string();
                content = content.child(
                    div()
                        .p_3()
                        .border_1()
                        .border_color(self.theme.border)
                        .rounded_lg()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(task["title"].as_str().unwrap_or(&id).to_string()),
                        )
                        .child(div().text_size(px(11.)).text_color(self.theme.muted).child(
                            format!("External · {}", task["status"].as_str().unwrap_or("")),
                        ))
                        .child(
                            self.button(format!("project-external-{id}"), "View details")
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.popup = Some(Popup::Raw(task.clone()));
                                    cx.notify()
                                })),
                        ),
                );
            }
        }
        panel.child(content)
    }
    fn project_select(
        &self,
        key: &'static str,
        label: &str,
        choices: Vec<(String, String)>,
        cx: &Context<Self>,
    ) -> Div {
        let value = self.projects_ui.draft[key].as_str().unwrap_or("");
        let label_value = choices
            .iter()
            .find(|(id, _)| id == value)
            .map(|(_, label)| label.as_str())
            .unwrap_or(if value.is_empty() { "Choose…" } else { value })
            .to_string();
        let mut field = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(label.to_string()),
            )
            .child(
                self.button(format!("project-select-{key}"), format!("{label_value}  ▾"))
                    .justify_between()
                    .border_1()
                    .border_color(self.theme.border)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.projects_ui.select = if s.projects_ui.select.as_deref() == Some(key) {
                            None
                        } else {
                            Some(key.into())
                        };
                        cx.notify()
                    })),
            );
        if self.projects_ui.select.as_deref() == Some(key) {
            let mut list = div()
                .id(ElementId::Name(format!("project-options-{key}").into()))
                .max_h(px(180.))
                .overflow_y_scroll()
                .border_1()
                .border_color(self.theme.border)
                .rounded_lg()
                .bg(self.theme.panel);
            if choices.is_empty() {
                list = list.child(
                    div()
                        .p_3()
                        .text_size(px(12.))
                        .text_color(self.theme.muted)
                        .child("No options available."),
                );
            }
            for (id, label) in choices {
                list = list.child(
                    self.row(format!("project-option-{key}-{id}"), label, id == value)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.projects_ui.draft[key] = json!(id);
                            s.projects_ui.select = None;
                            cx.notify()
                        })),
                );
            }
            field = field.child(list);
        }
        field
    }
    fn project_execution(&mut self, cloud: bool, cx: &mut Context<Self>) {
        if self.projects_ui.view["config"]["coordinatorAgent"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        {
            return;
        }
        if !cloud {
            self.projects_ui.draft["execution"] = json!({"kind":"local"});
        } else {
            let Some(account) = self.openma.account.clone() else {
                return;
            };
            match account.connection(None) {
                Ok(connection) if connection.provider.is_none() => {
                    self.projects_ui.draft["execution"] = json!({"kind":"cloud","baseUrl":connection.base_url,"userId":connection.user_id,"workspaceId":connection.workspace_id});
                    self.projects_ui.spawn(async move {
                        ResultMessage::Catalog(
                            async {
                                backchat_core::openma_cloud::OpenmaCloud::new(connection)?
                                    .catalog(None)
                                    .await
                            }
                            .await
                            .map_err(|e: anyhow::Error| e.to_string()),
                        )
                    });
                }
                Ok(_) => {
                    self.projects_ui.error =
                        Some("Choose an OpenMA workspace to run cloud projects.".into());
                    return;
                }
                Err(e) => {
                    self.projects_ui.error = Some(e.to_string());
                    return;
                }
            }
        }
        self.projects_ui.draft["coordinatorAgent"] = json!("");
        self.projects_ui.draft["workerAgent"] = json!("");
        cx.notify();
    }
    pub(super) fn render_project_overlay(&self, cx: &Context<Self>) -> AnyElement {
        if self.projects_ui.editor.is_none() {
            if self.projects_ui.select.as_deref() == Some("run") {
                let mut runs = Vec::new();
                for event in self.projects_ui.view["facts"]["events"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    if let Some(id) = event["payload"]["runId"].as_str() {
                        if !runs.contains(&id.to_string()) {
                            runs.push(id.to_string());
                        }
                    }
                }
                if !runs.contains(&self.projects_ui.run) {
                    runs.push(self.projects_ui.run.clone());
                }
                let mut menu = div()
                    .w(px(300.))
                    .rounded_lg()
                    .p_2()
                    .bg(self.theme.panel)
                    .border_1()
                    .border_color(self.theme.border)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
                for (index, run) in runs.into_iter().enumerate() {
                    menu = menu.child(
                        self.row(
                            format!("project-run-{run}"),
                            format!(
                                "Run {} · {}",
                                index + 1,
                                run.chars().take(8).collect::<String>()
                            ),
                            run == self.projects_ui.run,
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.projects_ui.run = run.clone();
                            s.projects_ui.select = None;
                            s.projects_ui.load();
                            cx.notify()
                        })),
                    );
                }
                return div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, _, cx| {
                            s.projects_ui.select = None;
                            cx.notify()
                        }),
                    )
                    .child(menu)
                    .into_any_element();
            }
            return div().into_any_element();
        }
        let mode = self.projects_ui.editor.unwrap();
        let title = match mode {
            "create" => "New project",
            "coordinator" => "Project coordinator",
            "resource" => "Add resource",
            "action" => match self.projects_ui.action {
                "delegate" => "Delegate work",
                "steer" => "Steer worker",
                "cancel" => "Cancel worker",
                _ => "Complete project",
            },
            "delete" => "Delete project?",
            "icon" => "Project icon",
            _ => "Project",
        };
        let mut body = div()
            .w(px(if mode == "coordinator" { 660. } else { 520. }))
            .max_w(relative(0.92))
            .max_h(relative(0.9))
            .flex()
            .flex_col()
            .bg(self.theme.panel)
            .border_1()
            .border_color(self.theme.border)
            .rounded_xl()
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px_6()
                    .pt_5()
                    .pb_4()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        self.button("project-dialog-close", "×")
                            .on_click(cx.listener(|s, _, _, cx| {
                                if !s.projects_ui.busy {
                                    s.projects_ui.editor = None;
                                    s.projects_ui.select = None;
                                    cx.notify()
                                }
                            })),
                    ),
            );
        let mut content = div()
            .id("project-form-scroll")
            .min_h_0()
            .overflow_y_scroll()
            .px_6()
            .py_2()
            .flex()
            .flex_col()
            .gap_5();
        match mode {
            "create" => {
                content = content
                    .child(self.project_field("Name (optional)", "name", false))
                    .child(self.project_field("Goal (optional)", "description", true))
                    .child(
                        div()
                            .child(self.section("Source folders (optional)"))
                            .child(self.project_folders(cx)),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(self.theme.muted)
                            .child("You can add folders, knowledge, and agent settings later."),
                    );
            }
            "coordinator" => {
                let mut tabs = div()
                    .flex()
                    .gap_1()
                    .pb_3()
                    .border_b_1()
                    .border_color(self.theme.border);
                for (key, label) in [
                    ("general", "General"),
                    ("context", "Context"),
                    ("agents", "Agents"),
                ] {
                    tabs = tabs.child(
                        self.button(format!("project-editor-{key}"), label)
                            .when(self.projects_ui.section == key, |d| d.bg(self.theme.bg))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.projects_ui.section = key;
                                s.projects_ui.select = None;
                                cx.notify()
                            })),
                    );
                }
                content = content.child(tabs);
                match self.projects_ui.section {
                    "general" => {
                        content = content
                            .child(self.project_field("Goal", "description", true))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(self.theme.muted)
                                    .child("What should your coordinator work toward?"),
                            )
                            .child(
                                self.button(
                                    "project-advanced",
                                    format!(
                                        "{} Advanced",
                                        if self.projects_ui.advanced {
                                            "▾"
                                        } else {
                                            "▸"
                                        }
                                    ),
                                )
                                .justify_start()
                                .on_click(cx.listener(
                                    |s, _, _, cx| {
                                        s.projects_ui.advanced = !s.projects_ui.advanced;
                                        cx.notify()
                                    },
                                )),
                            );
                        if self.projects_ui.advanced {
                            content = content.child(self.project_select(
                                "continuity",
                                "Conversation continuity",
                                vec![
                                    ("per-scope".into(), "One ongoing conversation".into()),
                                    (
                                        "per-run".into(),
                                        "Separate conversations for each run".into(),
                                    ),
                                ],
                                cx,
                            ));
                        }
                    }
                    "context" => {
                        if self.projects_ui.draft["execution"]["kind"] == "cloud" {
                            content = content.child(self.section("Repositories"));
                            for (index, (url, branch)) in
                                self.projects_ui.repositories.iter().enumerate()
                            {
                                content =
                                    content.child(
                                        div()
                                            .flex()
                                            .items_end()
                                            .gap_2()
                                            .child(div().flex_1().child(self.project_input(
                                                "Repository",
                                                url.clone(),
                                                false,
                                            )))
                                            .child(div().w(px(140.)).child(self.project_input(
                                                "Base ref",
                                                branch.clone(),
                                                false,
                                            )))
                                            .child(
                                                self.button(
                                                    format!("project-repo-remove-{index}"),
                                                    "×",
                                                )
                                                .on_click(cx.listener(move |s, _, _, cx| {
                                                    if index < s.projects_ui.repositories.len() {
                                                        s.projects_ui.repositories.remove(index);
                                                    }
                                                    cx.notify()
                                                })),
                                            ),
                                    );
                            }
                            if self.projects_ui.repositories.len() < 8 {
                                content = content.child(
                                    self.button("project-add-repo", "＋ Add repository")
                                        .on_click(
                                            cx.listener(|s, _, _, cx| s.add_repository("", "", cx)),
                                        ),
                                );
                            }
                        } else {
                            content=content.child(div().child(self.section("Source folders")).child(self.project_folders(cx))).child(self.project_field("Base ref","baseRef",false)).child(div().text_size(px(11.)).text_color(self.theme.muted).child("Workers get isolated checkouts from this branch or commit. Leave blank to use HEAD."));
                        }
                        content = content
                            .child(self.project_field("Instructions", "instructions", true))
                            .child(self.project_field("Context", "context", true));
                    }
                    _ => {
                        let cloud = self.projects_ui.draft["execution"]["kind"] == "cloud";
                        let locked = self.projects_ui.view["config"]["coordinatorAgent"]
                            .as_str()
                            .is_some_and(|s| !s.is_empty());
                        content=content.child(div().child(self.section("Execution location")).child(div().flex().gap_2().child(self.button("project-execution-local","▣ This computer").when(!cloud,|d|d.bg(self.theme.bg)).when(locked,|d|d.opacity(0.55)).on_click(cx.listener(|s,_,_,cx|s.project_execution(false,cx)))).child(self.button("project-execution-cloud","☁ Cloud").when(cloud,|d|d.bg(self.theme.bg)).when(locked,|d|d.opacity(0.55)).on_click(cx.listener(|s,_,_,cx|s.project_execution(true,cx)))))).child(div().text_size(px(12.)).text_color(self.theme.muted).child(if cloud{"Runs through your Projects worker, even when Backchat is closed."}else{"Backchat needs to stay open while agents work."}));
                        let agents: Vec<_> = if cloud {
                            self.projects_ui.catalog["cloudAgents"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|a| {
                                    Some((a["id"].as_str()?.into(), a["name"].as_str()?.into()))
                                })
                                .collect()
                        } else {
                            self.agents
                                .iter()
                                .filter(|a| a.installed && a.enabled)
                                .map(|a| (a.id.clone(), a.label.clone()))
                                .collect()
                        };
                        content = content
                            .child(self.project_select(
                                "coordinatorAgent",
                                "Coordinator agent",
                                agents.clone(),
                                cx,
                            ))
                            .child(self.project_select("workerAgent", "Worker agent", agents, cx));
                        if cloud {
                            let envs: Vec<_> = self.projects_ui.catalog["environments"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter(|e| e["type"] == "cloud")
                                .filter_map(|a| {
                                    Some((a["id"].as_str()?.into(), a["name"].as_str()?.into()))
                                })
                                .collect();
                            content = content
                                .child(self.project_select(
                                    "coordinatorEnvironment",
                                    "Coordinator environment",
                                    envs.clone(),
                                    cx,
                                ))
                                .child(self.project_select(
                                    "workerEnvironment",
                                    "Worker environment",
                                    envs,
                                    cx,
                                ));
                        }
                        content = content
                            .child(div().text_size(px(12.)).text_color(self.theme.muted).child(
                                "Agents use their existing connection and permission settings.",
                            ))
                            .child(
                                self.button("project-manage-agents", "Manage agents")
                                    .justify_start()
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.projects_ui.editor = None;
                                        s.previous_page = s.page.clone();
                                        s.page = Page::Settings("agents".into());
                                        cx.notify()
                                    })),
                            );
                    }
                }
            }
            "resource" => {
                content = content
                    .child(self.project_field("Name", "resourceName", false))
                    .child(self.project_field("Content", "resourceText", true));
            }
            "action" => {
                if self.projects_ui.action != "complete" {
                    content = content.child(self.project_field("Worker ID", "workerId", false));
                }
                content = content.child(self.project_field(
                    if self.projects_ui.action == "delegate" {
                        "Task"
                    } else {
                        "Message"
                    },
                    "actionText",
                    true,
                ));
            }
            "delete" => {
                content=content.child(div().text_size(px(13.)).child("Delete this project and its coordinator configuration? Source folders are kept."));
            }
            "icon" => {
                let icons = [
                    ("box", "projects.svg"),
                    ("folder", "folder-closed.svg"),
                    ("star", "star.svg"),
                    ("cloud", "cloud.svg"),
                    ("terminal", "terminal.svg"),
                    ("database", "database.svg"),
                    ("plugin", "plugin.svg"),
                    ("book", "book.svg"),
                    ("camera", "camera.svg"),
                    ("palette", "palette.svg"),
                    ("branch", "branch.svg"),
                    ("chat", "chat.svg"),
                ];
                let color = self.projects_ui.draft["icon"]["color"]
                    .as_str()
                    .unwrap_or("#7c3aed");
                let mut colors = div().flex().gap_2();
                for value in [
                    "#7c3aed", "#2563eb", "#0d9488", "#e11d48", "#d97706", "#c026d3", "#ff0080",
                    "#64748b",
                ] {
                    let rgb = u32::from_str_radix(value.trim_start_matches('#'), 16).unwrap();
                    colors = colors.child(
                        self.button(
                            format!("project-color-{rgb}"),
                            if value == color { "✓" } else { "" },
                        )
                        .size(px(26.))
                        .bg(gpui::rgb(rgb))
                        .text_color(gpui::rgb(0xffffff))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.projects_ui.draft["icon"]["kind"] = json!("icon");
                            s.projects_ui.draft["icon"]["color"] = json!(value);
                            cx.notify()
                        })),
                    );
                }
                let mut choices = div().flex().flex_wrap().gap_2();
                for (glyph, file) in icons {
                    choices = choices.child(
                        self.button(format!("project-glyph-{glyph}"), "")
                            .size(px(38.))
                            .child(icon(file, 20.))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                let color = s.projects_ui.draft["icon"]["color"]
                                    .as_str()
                                    .unwrap_or("#7c3aed")
                                    .to_string();
                                s.projects_ui.draft["icon"] =
                                    json!({"kind":"icon","glyph":glyph,"color":color});
                                cx.notify()
                            })),
                    );
                }
                let mut emojis = div().flex().flex_wrap().gap_2();
                for (index, emoji) in [
                    "🚀", "🌍", "🌱", "🌸", "🌈", "🔥", "⭐", "💎", "🎨", "🎵", "🎯", "🧩", "🛠️",
                    "⚡", "🧠", "🐳", "🐙", "🦊", "🐼", "🦋", "🍀", "☕", "🏠", "🏔️",
                ]
                .into_iter()
                .enumerate()
                {
                    emojis = emojis.child(
                        self.button(format!("project-emoji-{index}"), emoji)
                            .size(px(38.))
                            .text_size(px(20.))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.projects_ui.draft["icon"] = json!({"kind":"emoji","emoji":emoji});
                                cx.notify()
                            })),
                    );
                }
                content = content
                    .child(colors)
                    .child(choices)
                    .child(self.section("Emoji"))
                    .child(emojis);
            }
            _ => {}
        }
        if let Some(error) = &self.projects_ui.error {
            content = content.child(
                div()
                    .text_size(px(12.))
                    .text_color(self.theme.danger)
                    .child(error.clone()),
            );
        }
        body = body.child(content);
        let mut footer = div().px_6().py_5().flex().items_center().gap_2();
        if mode == "coordinator" {
            footer = footer.child(
                self.button("project-delete", "Delete project")
                    .text_color(self.theme.danger)
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.projects_ui.editor = Some("delete");
                        cx.notify()
                    })),
            );
        } else if mode == "icon" {
            footer = footer.child(
                self.button("project-icon-auto", "Automatic")
                    .on_click(cx.listener(|s, _, _, cx| s.save_project_icon(Value::Null, cx))),
            );
        }
        footer = footer
            .child(div().flex_1())
            .child(
                self.button("project-dialog-cancel", "Cancel")
                    .on_click(cx.listener(|s, _, _, cx| {
                        if !s.projects_ui.busy {
                            s.projects_ui.editor = None;
                            s.projects_ui.select = None;
                            cx.notify()
                        }
                    })),
            )
            .child(
                self.button(
                    "project-dialog-save",
                    if self.projects_ui.busy {
                        "Working…"
                    } else {
                        match mode {
                            "create" => "Create project",
                            "delete" => "Delete project",
                            "action" => "Send",
                            _ => "Save",
                        }
                    },
                )
                .bg(if mode == "delete" {
                    self.theme.danger
                } else {
                    self.theme.fg
                })
                .text_color(self.theme.bg)
                .on_click(cx.listener(move |s, _, _, cx| {
                    if s.projects_ui.busy {
                        return;
                    }
                    match mode {
                        "resource" => s.save_project_resource(None, cx),
                        "action" => s.save_project_action(cx),
                        "icon" => s.save_project_icon(s.projects_ui.draft["icon"].clone(), cx),
                        "delete" => {
                            if let (Some(service), Some(id)) =
                                (s.projects_ui.service.clone(), s.projects_ui.route.clone())
                            {
                                s.projects_ui.busy = true;
                                s.projects_ui.spawn(async move {
                                    ResultMessage::Deleted(
                                        service.remove(&id).await.map_err(|e| e.to_string()),
                                    )
                                });
                                cx.notify();
                            }
                        }
                        _ => s.save_project_form(cx),
                    }
                })),
            );
        div()
            .absolute()
            .inset_0()
            .bg(gpui::black().opacity(0.3))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    if !s.projects_ui.busy {
                        s.projects_ui.editor = None;
                        s.projects_ui.select = None;
                        cx.notify()
                    }
                }),
            )
            .child(body.child(footer))
            .into_any_element()
    }
    fn save_project_icon(&mut self, value: Value, cx: &mut Context<Self>) {
        let Some(id) = self.projects_ui.route.clone() else {
            return;
        };
        self.projects_ui.icons[&id] = value;
        match std::fs::write(
            self.root.join("backchat-project-icons.json"),
            serde_json::to_vec_pretty(&self.projects_ui.icons).unwrap(),
        ) {
            Ok(()) => self.projects_ui.editor = None,
            Err(e) => self.projects_ui.error = Some(e.to_string()),
        }
        cx.notify();
    }
}
fn project_sessions<'a>(view: &'a Value, run: &str) -> Vec<&'a Value> {
    view["facts"]["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| {
            view["config"]["continuity"] != "per-run"
                || s["workThreadId"]
                    .as_str()
                    .is_some_and(|s| s.contains(&format!(":run:{run}:")))
        })
        .collect()
}
fn last_turn<'a>(view: &'a Value, id: &str) -> &'a Value {
    static EMPTY: Value = Value::Null;
    view["facts"]["turns"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .find(|t| t["sessionId"] == id)
        .unwrap_or(&EMPTY)
}
fn project_response(view: &Value, turn: &Value) -> String {
    view["facts"]["agentEvents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| {
            e["turn_id"] == *turn
                && ["agent.message", "agent.message_chunk"]
                    .contains(&e["type"].as_str().unwrap_or(""))
        })
        .filter_map(|e| e["data"]["text"].as_str())
        .collect()
}
