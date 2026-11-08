//! Native counterparts of OpenMA.tsx, DirectAgentConnections and tenant task UI.
use super::*;
use backchat_core::{
    openma_account::{DEFAULT_ORIGIN, OpenmaAccount},
    openma_store::{OpenmaScope, scope_key},
    openma_tasks::{OpenmaTasks, TaskEvent},
    project_environments::ProjectBinding,
    project_service::ProjectService,
    runner::{OpenUrl, Runner},
};
use std::future::Future;
use std::sync::{Arc, Mutex, mpsc};
const PROVIDERS: [(&str, &str, &str); 4] = [
    ("openma", "OpenMA", "https://app.openma.ai"),
    (
        "claude-managed",
        "Claude Managed Agents",
        "https://api.anthropic.com",
    ),
    (
        "openai-agents",
        "OpenAI Agents API",
        "https://api.openai.com/v1",
    ),
    (
        "cursor-cloud",
        "Cursor Cloud Agents",
        "https://api.cursor.com",
    ),
];
enum OpenmaResult {
    Account {
        direct: bool,
        result: Result<(), String>,
    },
    Refresh {
        scope: String,
        result: Result<Vec<Value>, String>,
    },
    Catalog {
        scope: String,
        result: Result<Value, String>,
    },
    Files {
        task: String,
        result: Result<Vec<Value>, String>,
    },
    Environment {
        task: String,
        result: Result<Value, String>,
    },
    Preview {
        task: String,
        result: Result<Value, String>,
    },
    Snapshot(Value),
    TaskUpdated(Value),
    Sent {
        draft: String,
        text: String,
        snapshot: Option<Value>,
        error: Option<String>,
        restore: bool,
    },
    Update {
        task: String,
        result: Result<(), String>,
    },
    Action(Result<(), String>),
    Runner(Result<(), String>),
    Projects(Result<Vec<ProjectBinding>, String>),
}
struct OpenmaQueueEdit {
    editor: Entity<TextInput>,
    host_text: String,
}
pub(super) struct OpenmaState {
    queue_edits: HashMap<(String, String), OpenmaQueueEdit>,
    pub account: Option<Arc<OpenmaAccount>>,
    pub tasks: Option<Arc<OpenmaTasks>>,
    pub runner: Option<Arc<Runner>>,
    projects: Option<Arc<ProjectService>>,
    executor: Option<Arc<tokio::runtime::Runtime>>,
    services: Arc<crate::openma_services::OpenmaServices>,
    owner: String,
    task_subscription: Option<tokio::task::JoinHandle<()>>,
    tx: mpsc::Sender<OpenmaResult>,
    rx: mpsc::Receiver<OpenmaResult>,
    account_changes: Option<tokio::sync::watch::Receiver<Value>>,
    runner_changes: Option<tokio::sync::watch::Receiver<Value>>,
    pub state: Value,
    pub runner_state: Value,
    pub rows: Vec<Value>,
    pub(super) snapshots: HashMap<String, Value>,
    archive_confirm: Option<String>,
    side_panel: bool,
    files: HashMap<String, Vec<Value>>,
    environments: HashMap<String, Value>,
    previews: HashMap<String, Value>,
    detail_errors: HashMap<String, String>,
    catalogs: HashMap<String, Value>,
    catalog_errors: HashMap<String, String>,
    loading: HashSet<String>,
    tenant_errors: HashMap<String, String>,
    expanded: HashSet<String>,
    target_menu: Option<String>,
    pub drafts: HashMap<String, Value>,
    sending: HashSet<String>,
    project_cache: Arc<Mutex<Vec<ProjectInfo>>>,
    config_cache: Arc<Mutex<Value>>,
    pub bindings: Vec<ProjectBinding>,
    project_id: String,
    environment_id: String,
    project_menu: bool,
    environment_menu: bool,
    provider: String,
    provider_menu: bool,
    workspace_menu: bool,
    server: Entity<TextInput>,
    name: Entity<TextInput>,
    base_url: Entity<TextInput>,
    api_key: Entity<TextInput>,
    cursor_repo: Entity<TextInput>,
    cursor_branch: Entity<TextInput>,
    reply: Entity<TextInput>,
    direct_busy: bool,
    busy: bool,
    direct_error: Option<String>,
    error: Option<String>,
    saved: bool,
    initialized: bool,
}
fn open_browser() -> OpenUrl {
    Arc::new(|url| {
        Box::pin(async move {
            let status = tokio::process::Command::new("open")
                .arg(url)
                .status()
                .await?;
            anyhow::ensure!(status.success(), "Could not open the login browser");
            Ok(())
        })
    })
}
impl OpenmaState {
    pub fn new(
        root: &PathBuf,
        runtime: Option<backchat_core::runtime::RuntimeSender>,
        projects: &[ProjectInfo],
        config: &Value,
        cx: &mut Context<Backchat>,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let server = cx.new(|cx| TextInput::new(DEFAULT_ORIGIN, false, cx));
        server.update(cx, |i, cx| i.set_text(DEFAULT_ORIGIN, cx));
        let name = cx.new(|cx| TextInput::new("My agent service", false, cx));
        let base_url = cx.new(|cx| TextInput::new(DEFAULT_ORIGIN, false, cx));
        base_url.update(cx, |i, cx| i.set_text(DEFAULT_ORIGIN, cx));
        let api_key = cx.new(|cx| {
            let mut i = TextInput::new("", false, cx);
            i.masked = true;
            i
        });
        let cursor_repo = cx.new(|cx| TextInput::new("Repository URL (optional)", false, cx));
        let cursor_branch = cx.new(|cx| TextInput::new("Default branch", false, cx));
        let reply = cx.new(|cx| TextInput::new("Reply", true, cx));
        for input in [
            &server,
            &name,
            &base_url,
            &api_key,
            &cursor_repo,
            &cursor_branch,
            &reply,
        ] {
            cx.subscribe(input, |_, _, _, cx| cx.notify()).detach();
        }
        let services = crate::openma_services::OpenmaServices::shared(root, runtime, projects, config);
        let owner = format!("window-{}", uuid::Uuid::new_v4());
        let project_cache = services.project_cache.clone();
        let config_cache = services.config_cache.clone();
        let account = services.account.clone();
        let tasks = services.tasks.clone();
        let runner = services.runner.clone();
        let project_service = services.projects.clone();
        let executor = services.executor.clone();
        let error = services.error.clone();
        let task_subscription = if let (Some(tasks), Some(executor)) = (&tasks, &executor) {
            let mut stream = tasks.subscribe();
            let output = tx.clone();
            Some(executor.spawn(async move {
                loop {
                    let result = match stream.recv().await {
                        Ok(TaskEvent::Snapshot(snapshot)) => OpenmaResult::Snapshot(snapshot),
                        Ok(TaskEvent::Updated(task)) => OpenmaResult::TaskUpdated(task),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    };
                    if output.send(result).is_err() { break; }
                }
            }))
        } else { None };
        let state=account.as_ref().map(|a|a.state()).unwrap_or(json!({"status":"signed_out","baseUrl":DEFAULT_ORIGIN,"user":null,"workspaces":[],"activeWorkspaceId":null}));
        server.update(cx, |i, cx| {
            i.set_text(
                state["baseUrl"]
                    .as_str()
                    .unwrap_or(DEFAULT_ORIGIN)
                    .to_string(),
                cx,
            )
        });
        let runner_state = runner.as_ref().map(|r| r.state()).unwrap_or(Value::Null);
        let account_changes = account.as_ref().map(|a| a.subscribe());
        let runner_changes = runner.as_ref().map(|r| r.subscribe());
        let rows = tasks
            .as_ref()
            .and_then(|t| t.list(None).ok())
            .unwrap_or_default();
        Self {
            account,
            tasks,
            runner,
            projects: project_service,
            executor,
            services,
            owner,
            task_subscription,
            tx,
            rx,
            account_changes,
            runner_changes,
            state,
            runner_state,
            rows,
            snapshots: HashMap::new(),
            queue_edits: HashMap::new(),
            archive_confirm: None,
            side_panel: false,
            files: HashMap::new(),
            environments: HashMap::new(),
            previews: HashMap::new(),
            detail_errors: HashMap::new(),
            catalogs: HashMap::new(),
            catalog_errors: HashMap::new(),
            loading: HashSet::new(),
            tenant_errors: HashMap::new(),
            expanded: HashSet::new(),
            target_menu: None,
            drafts: HashMap::new(),
            sending: HashSet::new(),
            project_cache,
            config_cache,
            bindings: vec![],
            project_id: String::new(),
            environment_id: String::new(),
            project_menu: false,
            environment_menu: false,
            provider: "openma".into(),
            provider_menu: false,
            workspace_menu: false,
            server,
            name,
            base_url,
            api_key,
            cursor_repo,
            cursor_branch,
            reply,
            direct_busy: false,
            busy: false,
            direct_error: None,
            error,
            saved: false,
            initialized: false,
        }
    }
    pub fn apply_theme(&self, t: Theme, cx: &mut Context<Backchat>) {
        for edit in self.queue_edits.values() {
            edit.editor.update(cx, |i, cx| {
                i.foreground = t.fg;
                i.hint = t.subtle;
                i.font_size = 12.;
                cx.notify()
            });
        }
        for input in [
            &self.server,
            &self.name,
            &self.base_url,
            &self.api_key,
            &self.cursor_repo,
            &self.cursor_branch,
            &self.reply,
        ] {
            input.update(cx, |i, cx| {
                i.foreground = t.fg;
                i.hint = t.subtle;
                i.font_size = 12.;
                cx.notify()
            });
        }
    }
    fn spawn<F: Future<Output = OpenmaResult> + Send + 'static>(&self, work: F) {
        if let Some(executor) = &self.executor {
            let output = self.tx.clone();
            executor.spawn(async move {
                let _ = output.send(work.await);
            });
        }
    }
    fn scope(&self, workspace: &str) -> Option<OpenmaScope> {
        self.account
            .as_ref()?
            .connections()
            .into_iter()
            .find(|c| c.workspace_id == workspace)
            .map(|c| c.scope())
    }
    fn current_scope(&self) -> Option<OpenmaScope> {
        self.account
            .as_ref()?
            .connection(None)
            .ok()
            .map(|c| c.scope())
    }
}
impl Drop for OpenmaState {
    fn drop(&mut self) {
        if let Some(task) = self.task_subscription.take() { task.abort(); }
        if let Some(tasks) = &self.tasks { tasks.release_owner(&self.owner); }
    }
}
impl Backchat {
    pub(super) fn poll_openma(&mut self, cx: &mut Context<Self>) {
        *self.openma.project_cache.lock().unwrap() = self.projects.clone();
        *self.openma.config_cache.lock().unwrap() = self.config.clone();
        let mut changed = false;
        if !self.openma.initialized {
            self.openma.initialized = true;
            self.refresh_openma(None, cx);
            if let Some(runner) = self.openma.runner.clone().filter(|_| self.openma.services.claim_restore()) {
                self.openma.spawn(async move {
                    OpenmaResult::Runner(
                        runner
                            .restore(open_browser())
                            .await
                            .map_err(|e| e.to_string()),
                    )
                });
            }
        }
        if self
            .openma
            .account_changes
            .as_mut()
            .is_some_and(|r| r.has_changed().unwrap_or(false))
        {
            if let Some(r) = &mut self.openma.account_changes {
                r.borrow_and_update();
            }
            let next = self.openma.account.as_ref().unwrap().state();
            if next["baseUrl"] != self.openma.state["baseUrl"] {
                self.openma.server.update(cx, |i, cx| {
                    i.set_text(
                        next["baseUrl"]
                            .as_str()
                            .unwrap_or(DEFAULT_ORIGIN)
                            .to_string(),
                        cx,
                    )
                });
            }
            self.openma.state = next;
            self.openma.rows = self
                .openma
                .tasks
                .as_ref()
                .and_then(|t| t.list(None).ok())
                .unwrap_or_default();
            if self.openma.state["status"] != "signing_in" {
                self.refresh_openma(None, cx);
                self.load_openma_projects(cx);
            }
            changed = true;
        }
        if self
            .openma
            .runner_changes
            .as_mut()
            .is_some_and(|r| r.has_changed().unwrap_or(false))
        {
            if let Some(r) = &mut self.openma.runner_changes {
                self.openma.runner_state = r.borrow_and_update().clone();
            }
            changed = true;
        }
        let results: Vec<_> = self.openma.rx.try_iter().collect();
        for result in results {
            changed = true;
            match result {
                OpenmaResult::Account { direct, result } => {
                    if direct {
                        self.openma.direct_busy = false;
                        match result {
                            Ok(()) => {
                                self.openma.saved = true;
                                self.openma.api_key.update(cx, |i, cx| i.set_text("", cx));
                            }
                            Err(e) => self.openma.direct_error = Some(e),
                        }
                    } else {
                        self.openma.busy = false;
                        if let Err(e) = result {
                            self.openma.error = Some(e);
                        }
                    }
                }
                OpenmaResult::Refresh { scope, result } => {
                    self.openma.loading.remove(&format!("tasks:{scope}"));
                    match result {
                        Ok(rows) => {
                            self.openma.tenant_errors.remove(&scope);
                            let ids: HashSet<_> = rows
                                .iter()
                                .filter_map(|t| t["id"].as_str().map(str::to_owned))
                                .collect();
                            self.openma
                                .rows
                                .retain(|r| !ids.contains(r["id"].as_str().unwrap_or("")));
                            self.openma.rows.extend(rows);
                        }
                        Err(e) => {
                            self.openma.tenant_errors.insert(scope, e);
                        }
                    }
                }
                OpenmaResult::Catalog { scope, result } => {
                    self.openma.loading.remove(&format!("catalog:{scope}"));
                    match result {
                        Ok(value) => {
                            self.openma.catalog_errors.remove(&scope);
                            self.openma.catalogs.insert(scope, value);
                        }
                        Err(e) => {
                            self.openma.catalog_errors.insert(scope, e);
                        }
                    }
                }
                OpenmaResult::Snapshot(snapshot) => self.apply_openma_snapshot(snapshot, cx),
                OpenmaResult::TaskUpdated(task) => {
                    self.openma.rows.retain(|t| t["id"] != task["id"]);
                    self.openma.rows.push(task);
                }
                OpenmaResult::Sent {
                    draft,
                    text,
                    snapshot,
                    error,
                    restore,
                } => {
                    self.openma.sending.remove(&draft);
                    if let Some(snapshot) = snapshot {
                        let id = snapshot["task"]["id"].as_str().unwrap_or("").to_owned();
                        if self.active == draft {
                            self.active = id.clone();
                            self.page = Page::Chat;
                        }
                        self.openma.drafts.remove(&draft);
                        self.apply_openma_snapshot(snapshot, cx);
                        if let Some(tasks) = &self.openma.tasks {
                            if let Err(e) = tasks.open_task(&id, &self.openma.owner) {
                                self.openma.error = Some(e.to_string());
                            }
                        }
                    }
                    if let Some(error) = error {
                        self.notice = Some(error);
                        if restore {
                            let current = self.input.read(cx).text();
                            let restored = if current.trim().is_empty() {
                                text
                            } else {
                                format!("{text}\n{current}")
                            };
                            self.input.update(cx, |i, cx| i.set_text(restored, cx));
                        }
                    }
                }
                OpenmaResult::Files { task, result } => {
                    self.openma.loading.remove(&format!("files:{task}"));
                    match result {
                        Ok(files) => {
                            self.openma.detail_errors.remove(&format!("files:{task}"));
                            self.openma.files.insert(task, files);
                        }
                        Err(e) => {
                            self.openma.detail_errors.insert(format!("files:{task}"), e);
                        }
                    }
                }
                OpenmaResult::Environment { task, result } => {
                    self.openma.loading.remove(&format!("environment:{task}"));
                    match result {
                        Ok(environment) => {
                            self.openma
                                .detail_errors
                                .remove(&format!("environment:{task}"));
                            self.openma.environments.insert(task, environment);
                        }
                        Err(e) => {
                            self.openma
                                .detail_errors
                                .insert(format!("environment:{task}"), e);
                        }
                    }
                }
                OpenmaResult::Preview { task, result } => {
                    self.openma.loading.remove(&format!("preview:{task}"));
                    match result {
                        Ok(preview) => {
                            self.openma.detail_errors.remove(&format!("preview:{task}"));
                            self.openma.previews.insert(task, preview);
                        }
                        Err(e) => {
                            self.openma
                                .detail_errors
                                .insert(format!("preview:{task}"), e);
                        }
                    }
                }
                OpenmaResult::Update { task, result } => {
                    self.openma.loading.remove(&format!("update:{task}"));
                    if let Err(e) = result {
                        self.notice = Some(e);
                    }
                }
                OpenmaResult::Action(result) => {
                    if let Err(e) = result {
                        self.notice = Some(e)
                    }
                }
                OpenmaResult::Runner(result) => {
                    self.openma.busy = false;
                    if let Err(e) = result {
                        self.openma.error = Some(e);
                    }
                }
                OpenmaResult::Projects(result) => {
                    self.openma.busy = false;
                    match result {
                        Ok(bindings) => self.openma.bindings = bindings,
                        Err(e) => self.openma.error = Some(e),
                    }
                }
            }
        }
        let disabled = self.openma.direct_busy;
        for input in [
            &self.openma.name,
            &self.openma.base_url,
            &self.openma.api_key,
        ] {
            input.update(cx, |i, _| i.disabled = disabled);
        }
        let disabled = self.openma.busy || self.openma.state["status"] == "signing_in";
        self.openma.server.update(cx, |i, _| i.disabled = disabled);
        if changed {
            cx.notify();
        }
    }
    fn refresh_openma(&mut self, scope: Option<OpenmaScope>, cx: &mut Context<Self>) {
        let Some(tasks) = self.openma.tasks.clone() else {
            return;
        };
        let scopes = scope.map(|s| vec![s]).unwrap_or_else(|| {
            self.openma
                .account
                .as_ref()
                .map(|a| a.connections().into_iter().map(|c| c.scope()).collect())
                .unwrap_or_default()
        });
        for scope in scopes {
            let key = scope_key(&scope);
            if !self.openma.loading.insert(format!("tasks:{key}")) {
                continue;
            }
            let tasks = tasks.clone();
            self.openma.spawn(async move {
                OpenmaResult::Refresh {
                    scope: key,
                    result: tasks.refresh(Some(&scope)).await.map_err(|e| e.to_string()),
                }
            });
        }
        cx.notify();
    }
    fn load_openma_catalog(&mut self, scope: OpenmaScope, cx: &mut Context<Self>) {
        let Some(tasks) = self.openma.tasks.clone() else {
            return;
        };
        let key = scope_key(&scope);
        if !self.openma.loading.insert(format!("catalog:{key}")) {
            return;
        }
        self.openma.spawn(async move {
            let result = async {
                let c = tasks.account.connection(Some(&scope))?;
                tasks.catalog(&c).await
            }
            .await
            .map_err(|e: anyhow::Error| e.to_string());
            OpenmaResult::Catalog { scope: key, result }
        });
        cx.notify();
    }
    fn openma_account_action(
        &mut self,
        action: &str,
        value: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(account) = self.openma.account.clone() else {
            return;
        };
        if action == "cancel" {
            account.cancel_login();
            cx.notify();
            return;
        }
        if self.openma.busy {
            return;
        }
        self.openma.busy = true;
        self.openma.error = None;
        let action = action.to_string();
        let value = value.unwrap_or_default();
        self.openma.spawn(async move {
            let result = match action.as_str() {
                "login" => account
                    .login(&value, |url| async move {
                        let status = tokio::process::Command::new("open")
                            .arg(url)
                            .status()
                            .await?;
                        anyhow::ensure!(status.success(), "Could not open the login browser");
                        Ok(())
                    })
                    .await
                    .map(|_| ()),
                "logout" => account.logout().map(|_| ()),
                "select" => account.select_workspace(&value).map(|_| ()),
                "remove" => account.remove_direct(&value).map(|_| ()),
                _ => Err(anyhow::anyhow!("Unknown account action")),
            };
            OpenmaResult::Account {
                direct: false,
                result: result.map_err(|e| e.to_string()),
            }
        });
        cx.notify();
    }
    fn connect_openma_direct(&mut self, cx: &mut Context<Self>) {
        if self.openma.direct_busy {
            return;
        }
        let Some(account) = self.openma.account.clone() else {
            return;
        };
        let input = json!({"provider":self.openma.provider,"baseUrl":self.openma.base_url.read(cx).text(),"apiKey":self.openma.api_key.read(cx).text(),"name":self.openma.name.read(cx).text()});
        self.openma.direct_busy = true;
        self.openma.direct_error = None;
        self.openma.saved = false;
        self.openma.spawn(async move {
            OpenmaResult::Account {
                direct: true,
                result: account
                    .connect(&input)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
            }
        });
        cx.notify();
    }
    fn openma_runner_action(&mut self, enable: bool, cx: &mut Context<Self>) {
        let Some(runner) = self.openma.runner.clone() else {
            self.openma.error=Some("The local agent runtime could not start. Restart after correcting the startup error.".into());
            cx.notify();
            return;
        };
        self.openma.busy = true;
        self.openma.error = None;
        self.openma.spawn(async move {
            OpenmaResult::Runner(
                if enable {
                    runner.enable(open_browser()).await
                } else {
                    runner.disable()
                }
                .map_err(|e| e.to_string()),
            )
        });
        cx.notify();
    }
    fn load_openma_projects(&mut self, cx: &mut Context<Self>) {
        if let Some(service) = self.openma.projects.clone() {
            self.openma.spawn(async move {
                OpenmaResult::Projects(service.list().map_err(|e| e.to_string()))
            });
        }
        if let Some(scope) = self.openma.current_scope() {
            self.load_openma_catalog(scope, cx);
        }
    }
    fn link_openma_project(
        &mut self,
        binding: ProjectBinding,
        unlink: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(service) = self.openma.projects.clone() else {
            return;
        };
        self.openma.busy = true;
        self.openma.error = None;
        self.openma.spawn(async move {
            let result = async {
                if unlink {
                    service.unlink(&binding).await?;
                } else {
                    service.link(&binding).await?;
                }
                service.list()
            }
            .await
            .map_err(|e: anyhow::Error| e.to_string());
            OpenmaResult::Projects(result)
        });
        cx.notify();
    }
    fn openma_field(&self, label: &str, input: Entity<TextInput>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(self.theme.muted)
                    .child(label.to_string()),
            )
            .child(
                div()
                    .h(px(32.))
                    .px_3()
                    .rounded_md()
                    .border_1()
                    .border_color(self.theme.border)
                    .bg(self.theme.bg)
                    .child(input),
            )
    }
    fn openma_section(&self, title: &str, description: &str, content: Div) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(title.to_string()),
                    )
                    .when(!description.is_empty(), |d| {
                        d.child(
                            div()
                                .mt_1()
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(self.theme.muted)
                                .child(description.to_string()),
                        )
                    }),
            )
            .child(content)
    }
    pub(super) fn render_openma_settings(&self, cx: &Context<Self>) -> Div {
        let l = self.layout();
        let o = &self.openma;
        let mut direct = div()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(self.theme.border)
            .bg(self.theme.panel)
            .flex()
            .flex_col()
            .gap_3();
        let provider = PROVIDERS
            .iter()
            .find(|p| p.0 == o.provider)
            .unwrap_or(&PROVIDERS[0]);
        let mut protocol = div()
            .child(
                div()
                    .mb_1()
                    .text_size(px(12.))
                    .text_color(self.theme.muted)
                    .child(self.tr("Protocol", "协议")),
            )
            .child(
                self.button("openma-provider", format!("{}  ⌄", provider.1))
                    .w_full()
                    .justify_between()
                    .h(px(32.))
                    .px_3()
                    .border_1()
                    .border_color(self.theme.border)
                    .bg(self.theme.bg)
                    .when(o.direct_busy, |d| d.opacity(0.5))
                    .on_click(cx.listener(|s, _, _, cx| {
                        if !s.openma.direct_busy {
                            s.openma.provider_menu = !s.openma.provider_menu;
                            cx.notify()
                        }
                    })),
            );
        if o.provider_menu {
            let mut menu = div()
                .p_1()
                .mt_1()
                .rounded_md()
                .border_1()
                .border_color(self.theme.border)
                .bg(self.theme.bg);
            for (id, label, base) in PROVIDERS {
                menu = menu.child(
                    self.row(format!("provider-{id}"), label, o.provider == id)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.openma.provider = id.into();
                            s.openma.provider_menu = false;
                            s.openma.base_url.update(cx, |i, cx| i.set_text(base, cx));
                            cx.notify()
                        })),
                );
            }
            protocol = protocol.child(menu);
        }
        direct=direct.child(protocol).child(self.openma_field(self.tr("Tenant name (optional)","租户名称（选填）"),o.name.clone())).child(self.openma_field(self.tr("Base URL","服务地址"),o.base_url.clone())).child(div().mt_1().text_size(px(11.)).text_color(self.theme.subtle).child(if o.provider=="openai-agents"{self.tr("Use the SDK base URL including /v1; OpenMA's compatibility endpoint is /openai/v1.","填写 SDK base URL，含 /v1；OpenMA 兼容入口为 /openai/v1。")}else{self.tr("Use the service root without /v1.","填写服务根地址，不含 /v1。")})).child(self.openma_field("API Key",o.api_key.clone())).child(div().flex().items_center().gap_3().child(self.button("openma-connect",if o.direct_busy{self.tr("Saving…","保存中…")}else{self.tr("Add tenant","添加租户")}).bg(self.theme.fg).text_color(self.theme.bg).when(o.direct_busy,|d|d.opacity(0.5)).on_click(cx.listener(|s,_,_,cx|s.connect_openma_direct(cx)))).when(o.saved,|d|d.child(div().text_size(px(11.)).text_color(self.theme.muted).child(self.tr("Saved. Open the tenant in the sidebar; its first load verifies the connection.","已保存。可从侧栏打开该租户；首次加载会验证连接。")))));
        if let Some(error) = &o.direct_error {
            direct = direct.child(
                div()
                    .text_size(px(12.))
                    .text_color(self.theme.danger)
                    .child(error.clone()),
            );
        }
        let mut direct_list = div().flex().flex_col().gap_2().child(direct);
        for workspace in o.state["workspaces"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|w| w["provider"].is_string())
        {
            let id = workspace["id"].as_str().unwrap_or("").to_string();
            let select = id.clone();
            let remove = id.clone();
            let provider = PROVIDERS
                .iter()
                .find(|p| workspace["provider"] == p.0)
                .map(|p| p.1)
                .unwrap_or("OpenMA");
            direct_list = direct_list.child(
                div()
                    .p_3()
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
                                    .child(workspace["name"].as_str().unwrap_or(&id).to_string()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(self.theme.subtle)
                                    .truncate()
                                    .child(format!(
                                        "{provider} · {}",
                                        workspace["baseUrl"].as_str().unwrap_or("")
                                    )),
                            ),
                    )
                    .child(
                        self.button(format!("connection-select-{id}"), self.tr("Select", "选择"))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.openma_account_action("select", Some(select.clone()), cx)
                            })),
                    )
                    .child(
                        self.button(format!("connection-remove-{id}"), self.tr("Remove", "移除"))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.openma_account_action("remove", Some(remove.clone()), cx)
                            })),
                    ),
            );
        }
        let has_account = o.state["workspaces"]
            .as_array()
            .is_some_and(|a| a.iter().any(|w| w["provider"].is_null()));
        let signed = o.state["status"] == "signed_in";
        let signing = o.state["status"] == "signing_in";
        let mut account = div()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(self.theme.border)
            .bg(self.theme.panel)
            .flex()
            .flex_col()
            .gap_3();
        if has_account && !o.state["user"].is_null() {
            account = account.child(
                div()
                    .p_3()
                    .rounded_md()
                    .bg(self.theme.bubble)
                    .flex()
                    .justify_between()
                    .child(
                        div()
                            .child(
                                div().text_size(px(12.)).child(
                                    o.state["user"]["name"].as_str().unwrap_or("").to_string(),
                                ),
                            )
                            .child(div().text_size(px(11.)).text_color(self.theme.muted).child(
                                o.state["user"]["email"].as_str().unwrap_or("").to_string(),
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(self.theme.subtle)
                            .child(if signed {
                                self.tr("Signed in", "已登录")
                            } else if o.state["status"] == "expired" {
                                self.tr("Expired", "已过期")
                            } else {
                                self.tr("Sign in", "登录")
                            }),
                    ),
            );
        }
        account = account.child(self.openma_field(self.tr("Server", "服务器"), o.server.clone()));
        let workspaces = o.state["workspaces"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if !workspaces.is_empty() {
            let name = workspaces
                .iter()
                .find(|w| w["id"] == o.state["activeWorkspaceId"])
                .and_then(|w| w["name"].as_str())
                .unwrap_or(self.tr("Choose a workspace", "选择工作区"));
            let mut field = div()
                .child(
                    div()
                        .mb_1()
                        .text_size(px(12.))
                        .text_color(self.theme.muted)
                        .child(self.tr("Workspace", "工作区")),
                )
                .child(
                    self.button("openma-workspace", format!("{name}  ⌄"))
                        .w_full()
                        .justify_between()
                        .h(px(32.))
                        .border_1()
                        .border_color(self.theme.border)
                        .bg(self.theme.bg)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if !s.openma.busy && s.openma.state["status"] != "signing_in" {
                                s.openma.workspace_menu = !s.openma.workspace_menu;
                                cx.notify()
                            }
                        })),
                );
            if o.workspace_menu {
                for workspace in workspaces {
                    let id = workspace["id"].as_str().unwrap_or("").to_string();
                    field = field.child(
                        self.row(
                            format!("workspace-{id}"),
                            workspace["name"].as_str().unwrap_or(&id).to_string(),
                            o.state["activeWorkspaceId"] == id,
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.openma.workspace_menu = false;
                            s.openma_account_action("select", Some(id.clone()), cx);
                        })),
                    );
                }
            }
            account = account.child(field);
        }
        if o.state["status"] == "expired" {
            account = account.child(
                div()
                    .text_size(px(12.))
                    .text_color(self.theme.danger)
                    .child(self.tr(
                        "Your authorization expired. Sign in again to continue.",
                        "授权已过期，请重新登录。",
                    )),
            );
        }
        let mut buttons = div().flex().items_center().gap_2();
        if signing {
            buttons = buttons
                .child(
                    self.button("openma-cancel", self.tr("Cancel", "取消"))
                        .on_click(
                            cx.listener(|s, _, _, cx| s.openma_account_action("cancel", None, cx)),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(self.theme.muted)
                        .child(self.tr("Waiting for browser sign-in…", "等待浏览器登录…")),
                );
        } else {
            buttons = buttons.child(
                self.button(
                    "openma-login",
                    if has_account && signed {
                        self.tr("Sign in again", "重新登录")
                    } else {
                        self.tr("Sign in", "登录")
                    },
                )
                .bg(self.theme.fg)
                .text_color(self.theme.bg)
                .when(o.busy, |d| d.opacity(0.5))
                .on_click(cx.listener(|s, _, _, cx| {
                    let server = s.openma.server.read(cx).text();
                    s.openma_account_action("login", Some(server), cx)
                })),
            );
        }
        if has_account {
            buttons = buttons.child(
                self.button("openma-logout", self.tr("Sign out", "退出登录"))
                    .when(o.busy, |d| d.opacity(0.5))
                    .on_click(
                        cx.listener(|s, _, _, cx| s.openma_account_action("logout", None, cx)),
                    ),
            );
        }
        account = account.child(buttons);
        if let Some(error) = &o.error {
            account = account.child(
                div()
                    .text_size(px(12.))
                    .text_color(self.theme.danger)
                    .child(error.clone()),
            );
        }
        let mut content=div().max_w(px(l.px(800.))).w_full().mx_auto().flex().flex_col().gap(px(l.px(32.))).text_size(px(l.px(12.))).child(div().text_size(px(l.px(24.))).letter_spacing(px(l.px(-0.48))).font_weight(FontWeight::MEDIUM).child("OpenMA")).child(self.openma_section(self.tr("Agent connections","Agent 服务连接"),self.tr("Each connection appears as a separate tenant in the sidebar, alongside your OpenMA workspaces.","每个连接作为独立租户显示在侧栏，与 OpenMA 租户并存。"),direct_list)).child(self.openma_section("OpenMA",self.tr("Connect your OpenMA account to work across cloud agents and local runners.","连接 OpenMA 账号，使用云端智能体和本地运行器。"),account));
        if signed && o.state["provider"].is_null() && o.state["canManageRuntimes"] != false {
            let enabled = o.runner_state["enabled"] == true;
            let runner=div().p_4().rounded_lg().border_1().border_color(self.theme.border).bg(self.theme.panel).child(div().flex().items_start().gap_3().child(self.button("openma-runner",if enabled{"☑"}else{"☐"}).when(o.busy||o.state["activeWorkspaceId"].is_null(),|d|d.opacity(0.4)).on_click(cx.listener(move|s,_,_,cx|{if !s.openma.busy&&!s.openma.state["activeWorkspaceId"].is_null(){s.openma_runner_action(!enabled,cx);}}))).child(div().flex_1().child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).child(if o.runner_state["hosting"]=="external"{self.tr("Use existing runner","使用已有运行器")}else{self.tr("Connect this machine","连接此机器")})).child(div().mt_1().text_size(px(11.)).text_color(self.theme.muted).child(self.tr("Make local agents and linked project environments available to this workspace.","让此工作区使用本机智能体和已关联项目环境。"))))).child(div().mt_2().text_size(px(11.)).text_color(self.theme.subtle).child(o.runner_state["status"].as_str().unwrap_or("disabled").to_string())).when(o.runner_state["message"].is_string(),|d|d.child(div().text_size(px(11.)).text_color(self.theme.subtle).child(o.runner_state["message"].as_str().unwrap().to_string()))).when(o.runner_state["status"]=="registering",|d|d.child(self.button("runner-cancel",self.tr("Cancel","取消")).on_click(cx.listener(|s,_,_,cx|s.openma_runner_action(false,cx)))));
            content = content.child(self.openma_section(self.tr("Runner", "运行器"), "", runner));
        }
        if signed && o.state["provider"].is_null() && !o.state["activeWorkspaceId"].is_null() {
            content = content.child(self.render_openma_project_bindings(cx));
        }
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .pt(px(l.shell.page_top))
            .child(
                div()
                    .id("openma-settings-scroll")
                    .px(px(l.px(32.)))
                    .pt(px(l.px(8.)))
                    .pb(px(l.px(64.)))
                    .size_full()
                    .overflow_y_scroll()
                    .child(content),
            )
    }
    fn render_openma_project_bindings(&self, cx: &Context<Self>) -> Div {
        let o = &self.openma;
        let scope = o.current_scope();
        let key = scope.as_ref().map(scope_key).unwrap_or_default();
        let catalog = o.catalogs.get(&key);
        let selected_env = catalog
            .and_then(|c| c["environments"].as_array())
            .and_then(|a| a.iter().find(|e| e["id"] == o.environment_id));
        let manages =
            o.runner_state["hosting"] == "backchat" && o.runner_state["runtimeId"].is_string();
        let mut content = div()
            .pt_4()
            .border_t_1()
            .border_color(self.theme.border)
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.tr("Project environments", "项目环境")),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(self.theme.muted)
                    .child(self.tr(
                        "Link a local project to an OpenMA environment.",
                        "将本地项目关联到 OpenMA 环境。",
                    )),
            );
        content = content.child(
            self.button(
                "binding-project",
                self.projects
                    .iter()
                    .find(|p| p.id == o.project_id)
                    .map(|p| format!("{}  ⌄", p.name))
                    .unwrap_or(self.tr("Choose project  ⌄", "选择项目  ⌄").into()),
            )
            .w_full()
            .h(px(36.))
            .justify_start()
            .border_1()
            .border_color(self.theme.border)
            .on_click(cx.listener(|s, _, _, cx| {
                if !s.openma.busy {
                    s.openma.project_menu = !s.openma.project_menu;
                    cx.notify()
                }
            })),
        );
        if o.project_menu {
            for p in &self.projects {
                let id = p.id.clone();
                content = content.child(
                    self.row(
                        format!("binding-project-{id}"),
                        p.name.clone(),
                        id == o.project_id,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.openma.project_id = id.clone();
                        s.openma.project_menu = false;
                        cx.notify()
                    })),
                );
            }
        }
        content = content.child(
            self.button(
                "binding-environment",
                selected_env
                    .and_then(|e| e["name"].as_str())
                    .map(|s| format!("{s}  ⌄"))
                    .unwrap_or(self.tr("Choose environment  ⌄", "选择环境  ⌄").into()),
            )
            .w_full()
            .h(px(36.))
            .justify_start()
            .border_1()
            .border_color(self.theme.border)
            .on_click(cx.listener(|s, _, _, cx| {
                if !s.openma.busy {
                    s.openma.environment_menu = !s.openma.environment_menu;
                    if let Some(scope) = s.openma.current_scope() {
                        s.load_openma_catalog(scope, cx);
                    }
                    cx.notify()
                }
            })),
        );
        if o.environment_menu {
            for env in catalog
                .and_then(|c| c["environments"].as_array())
                .into_iter()
                .flatten()
                .filter(|e| {
                    e["type"] == "cloud"
                        || e["runtimeId"].is_null()
                        || e["runtimeId"] == o.runner_state["runtimeId"]
                })
            {
                let disabled = env["type"] == "self_hosted" && !manages;
                let id = env["id"].as_str().unwrap_or("").to_string();
                content = content.child(
                    self.row(
                        format!("binding-env-{id}"),
                        format!(
                            "{} · {}",
                            env["name"].as_str().unwrap_or(&id),
                            if env["type"] == "cloud" {
                                self.tr("Cloud", "云端")
                            } else {
                                self.tr("Local", "本机")
                            }
                        ),
                        id == o.environment_id,
                    )
                    .when(disabled, |d| d.opacity(0.4))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !disabled {
                            s.openma.environment_id = id.clone();
                            s.openma.environment_menu = false;
                            cx.notify()
                        }
                    })),
                );
            }
        }
        let enabled = !o.busy
            && !o.project_id.is_empty()
            && selected_env.is_some()
            && selected_env.is_none_or(|e| e["type"] != "self_hosted" || manages);
        let runtime = if selected_env.is_some_and(|e| e["type"] == "self_hosted") {
            o.runner_state["runtimeId"].as_str().map(str::to_owned)
        } else {
            None
        };
        content = content.child(
            div()
                .flex()
                .gap_2()
                .child(
                    self.button("binding-link", self.tr("Link environment", "关联环境"))
                        .bg(self.theme.fg)
                        .text_color(self.theme.bg)
                        .when(!enabled, |d| d.opacity(0.4))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if enabled {
                                s.link_openma_project(
                                    ProjectBinding {
                                        project_id: s.openma.project_id.clone(),
                                        environment_id: s.openma.environment_id.clone(),
                                        runtime_id: runtime.clone(),
                                    },
                                    false,
                                    cx,
                                )
                            }
                        })),
                )
                .child(
                    self.button("openma-manage", self.tr("Manage resources", "管理资源"))
                        .on_click(cx.listener(|s, _, _, cx| {
                            if let Some(account) = &s.openma.account {
                                if let Ok(c) = account.connection(None) {
                                    cx.open_url(&format!("{}/settings", c.base_url));
                                }
                            }
                        })),
                ),
        );
        for binding in &o.bindings {
            let item = binding.clone();
            let name = self
                .projects
                .iter()
                .find(|p| p.id == binding.project_id)
                .map(|p| p.name.as_str())
                .unwrap_or(&binding.project_id);
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(12.))
                    .child(format!("{name} → {}", binding.environment_id))
                    .child(
                        self.button(
                            format!("binding-unlink-{}", binding.environment_id),
                            self.tr("Unlink", "取消关联"),
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if !s.openma.busy {
                                s.link_openma_project(item.clone(), true, cx)
                            }
                        })),
                    ),
            );
        }
        content
    }
}

fn remote_targets(scope: &OpenmaScope, catalog: &Value) -> Vec<(Value, bool)> {
    let mut out = vec![];
    for environment in catalog["environments"].as_array().into_iter().flatten() {
        let (kind, runtime, runtime_name, offline, agents) = if environment["type"] == "cloud" {
            (
                "cloud",
                Value::Null,
                json!("Cloud"),
                false,
                catalog["cloudAgents"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            )
        } else {
            let Some(runner) = catalog["runners"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|r| r["id"] == environment["runtimeId"])
            else {
                continue;
            };
            (
                "runner",
                runner["id"].clone(),
                runner["name"].clone(),
                runner["status"] != "online",
                runner["agents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|a| a["bindings"].as_array().cloned().unwrap_or_default())
                    .collect(),
            )
        };
        for agent in agents {
            out.push((json!({"baseUrl":scope.base_url,"userId":scope.user_id,"workspaceId":scope.workspace_id,"kind":kind,"agentId":agent["id"],"agentName":agent["name"],"environmentId":environment["id"],"environmentName":environment["name"],"runtimeId":runtime,"runtimeName":runtime_name}),offline));
        }
    }
    out
}
impl Backchat {
    pub(super) fn is_openma(&self) -> bool {
        self.openma.drafts.contains_key(&self.active)
            || self.openma.rows.iter().any(|r| r["id"] == self.active)
            || self.openma.snapshots.contains_key(&self.active)
    }
    pub(super) fn detach_openma(&self) {
        if let Some(tasks) = &self.openma.tasks {
            tasks.detach(&self.active, &self.openma.owner);
        }
    }
    fn apply_openma_snapshot(&mut self, snapshot: Value, cx: &mut Context<Self>) {
        let Some(id) = snapshot["task"]["id"].as_str().map(str::to_owned) else {
            return;
        };
        match backchat_core::openma_projection::project_openma_task(&snapshot) {
            Ok(projection) => {
                let queued = projection["row"]["queuedPrompts"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                self.openma.queue_edits.retain(|(owner, turn), edit| {
                    if owner != &id {
                        return true;
                    }
                    let Some(prompt) = queued.iter().find(|p| p["turn_id"] == *turn) else {
                        return false;
                    };
                    let text = prompt["text"].as_str().unwrap_or("");
                    if edit.host_text != text {
                        edit.host_text = text.to_string();
                        edit.editor
                            .update(cx, |i, cx| i.set_text(text.to_string(), cx));
                    }
                    true
                });
                let chat = remote_chat_projection(&projection);
                self.chats.insert(id.clone(), chat);
                let mut snapshot = snapshot;
                snapshot["projection"] = projection;
                self.openma.rows.retain(|r| r["id"] != id);
                self.openma.rows.push(snapshot["task"].clone());
                self.openma.snapshots.insert(id, snapshot);
            }
            Err(e) => self.notice = Some(format!("Could not read remote conversation: {e:#}")),
        }
        if self.follow {
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
    }
    pub(crate) fn openma_test_snapshot(&self,cx:&App)->Value {
        json!({"active":self.active,"snapshot":self.openma.snapshots.get(&self.active),"rows":self.openma.rows,"editing":self.openma.queue_edits.iter().map(|((owner,turn),edit)|json!({"owner":owner,"turn":turn,"text":edit.editor.read(cx).text()})).collect::<Vec<_>>()})
    }
    pub(super) fn open_remote_task(&mut self, id: String, w: &mut Window, cx: &mut Context<Self>) {
        self.openma.queue_edits.clear();
        self.detach_openma();
        self.active = id.clone();
        self.page = Page::Chat;
        self.popup = None;
        self.openma.target_menu = None;
        self.attachments.clear();
        self.follow = true;
        if self.openma.side_panel {
            self.load_openma_details(cx);
        }
        if let Some(tasks) = &self.openma.tasks {
            match tasks.open_task(&id, &self.openma.owner) {
                Ok(snapshot) => self.apply_openma_snapshot(snapshot, cx),
                Err(e) => self.notice = Some(format!("Could not open remote conversation: {e:#}")),
            }
        }
        self.input.update(cx, |i, cx| {
            i.set_text(self.drafts.get(&id).cloned().unwrap_or_default(), cx)
        });
        w.focus(&self.input.read(cx).focus);
        cx.notify();
    }
    fn draft_openma_target(&mut self, mut target: Value, w: &mut Window, cx: &mut Context<Self>) {
        self.new_chat(w, cx);
        if self.openma.state["workspaces"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|s| s["id"] == target["workspaceId"] && s["provider"] == "cursor-cloud")
        {
            target["cursor"] = json!({"sourcePath":self.cwd});
            self.openma
                .cursor_repo
                .update(cx, |i, cx| i.set_text("", cx));
            self.openma
                .cursor_branch
                .update(cx, |i, cx| i.set_text("", cx));
        }
        self.openma.drafts.insert(self.active.clone(), target);
        self.openma.target_menu = None;
        cx.notify();
    }
    pub(super) fn send_openma(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().trim().to_string();
        if text.is_empty() || self.openma.sending.contains(&self.active) {
            return;
        }
        let Some(tasks) = self.openma.tasks.clone() else {
            return;
        };
        let draft = self.active.clone();
        let target = self.openma.drafts.get(&draft).cloned().map(|mut t| {
            if !t["cursor"].is_null() {
                let repo = self.openma.cursor_repo.read(cx).text();
                let branch = self.openma.cursor_branch.read(cx).text();
                if !repo.trim().is_empty() {
                    t["cursor"]["repoUrl"] = json!(repo.trim());
                }
                if !branch.trim().is_empty() {
                    t["cursor"]["startingRef"] = json!(branch.trim());
                }
            }
            t
        });
        self.openma.sending.insert(draft.clone());
        self.input.update(cx, |i, cx| i.set_text("", cx));
        self.drafts.remove(&draft);
        self.save_drafts();
        self.follow = true;
        self.openma.spawn(async move {
            let mut snapshot = None;
            let mut restore = true;
            let operation = Uuid::new_v4().to_string();
            let result = async {
                let id = if let Some(target) = target {
                    let created = tasks.create(&target, &text).await?;
                    let id = created["task"]["id"]
                        .as_str()
                        .ok_or_else(|| anyhow::anyhow!("Remote task has no identifier"))?
                        .to_string();
                    snapshot = Some(created);
                    id
                } else {
                    draft.clone()
                };
                let result = tasks.send(&id, &operation, &text).await;
                let current = tasks.snapshot(&id)?;
                restore = !current["operations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|op| op["id"] == operation);
                snapshot = Some(current);
                result
            }
            .await;
            OpenmaResult::Sent {
                draft,
                text,
                snapshot,
                error: result.err().map(|e: anyhow::Error| e.to_string()),
                restore,
            }
        });
        cx.notify();
    }
    pub(super) fn archive_openma_task(&self,id:&str)->Option<mpsc::Receiver<Result<(),String>>> {
        if !self.openma.rows.iter().any(|row|row["id"]==id){return None;}
        let(tx,rx)=mpsc::channel();let id=id.to_string();
        if let(Some(tasks),Some(executor))=(self.openma.tasks.clone(),self.openma.executor.as_ref()){
            executor.spawn(async move{let result=tasks.update(&id,&json!({"archived":true})).await.map(|_|()).map_err(|e|e.to_string());let _=tx.send(result);});
        }else{let _=tx.send(Err("OpenMA task service unavailable".into()));}
        Some(rx)
    }
    fn update_openma_task(&mut self, id: String, patch: Value, cx: &mut Context<Self>) {
        let Some(tasks) = self.openma.tasks.clone() else {
            return;
        };
        if !self.openma.loading.insert(format!("update:{id}")) {
            return;
        }
        self.openma.spawn(async move {
            OpenmaResult::Update {
                result: tasks
                    .update(&id, &patch)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
                task: id,
            }
        });
        cx.notify();
    }
    fn interrupt_openma(&mut self, cx: &mut Context<Self>) {
        let Some(tasks) = self.openma.tasks.clone() else {
            return;
        };
        let id = self.active.clone();
        self.openma.spawn(async move {
            OpenmaResult::Action(tasks.interrupt(&id).await.map_err(|e| e.to_string()))
        });
        cx.notify();
    }
    fn respond_openma(&mut self, request: String, response: Value, cx: &mut Context<Self>) {
        let Some(tasks) = self.openma.tasks.clone() else {
            return;
        };
        let id = self.active.clone();
        self.openma.spawn(async move {
            OpenmaResult::Action(
                tasks
                    .respond(&id, &request, &response)
                    .await
                    .map_err(|e| e.to_string()),
            )
        });
        cx.notify();
    }
    pub(super) fn render_openma_tenants(&self, cx: &Context<Self>) -> Div {
        let mut sections = div().flex().flex_col();
        for workspace in self.openma.state["workspaces"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let id = workspace["id"].as_str().unwrap_or("").to_string();
            let Some(scope) = self.openma.scope(&id) else {
                continue;
            };
            let key = scope_key(&scope);
            let expanded = self.openma.expanded.contains(&key);
            let select = key.clone();
            let menu = key.clone();
            let menu_scope = scope.clone();
            let l = self.layout();
            let enabled =
                workspace["expired"] != true && self.openma.state["status"] != "signing_in";
            let mut section = div().mt(px(l.px(12.))).child(
                self.sidebar_grid(format!("tenant-{id}"), 0, false)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(l.px(11.)))
                            .child(
                                workspace["name"]
                                    .as_str()
                                    .filter(|n| !n.is_empty())
                                    .unwrap_or(&id)
                                    .to_string(),
                            ),
                    )
                    .child(
                        icon(
                            if expanded {
                                "chevron-down.svg"
                            } else {
                                "chevron-right.svg"
                            },
                            l.control.icon,
                        )
                        .text_color(self.theme.subtle)
                        .opacity(0.)
                        .group_hover("sidebar-row", |d| d.opacity(1.)),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !s.openma.expanded.remove(&select) {
                            s.openma.expanded.insert(select.clone());
                        }
                        cx.notify()
                    })),
            );
            if expanded {
                section = section.child(if enabled {
                    self.sidebar_grid(format!("tenant-new-{id}"), 0, false)
                        .child(icon("plus.svg", l.sidebar.icon).text_color(self.theme.subtle))
                        .child(div().flex_1().child(self.tr("New chat", "新对话")))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.openma.target_menu = if s.openma.target_menu.as_deref() == Some(&menu)
                            {
                                None
                            } else {
                                Some(menu.clone())
                            };
                            s.load_openma_catalog(menu_scope.clone(), cx);
                            cx.notify()
                        }))
                } else {
                    self.sidebar_grid(format!("tenant-login-{id}"), 0, false)
                        .child(self.tr("Sign in", "登录"))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.previous_page = s.page.clone();
                            s.page = Page::Settings("openma".into());
                            cx.notify()
                        }))
                });
            }
            if expanded && self.openma.target_menu.as_deref() == Some(&key) {
                section = section.child(self.render_openma_target_menu(&scope, cx));
            }
            if expanded {
                let mut rows: Vec<_> = self
                    .openma
                    .rows
                    .iter()
                    .filter(|r| {
                        r["workspaceId"] == scope.workspace_id
                            && r["baseUrl"] == scope.base_url
                            && r["userId"] == scope.user_id
                            && r["archivedAt"].is_null()
                    })
                    .collect();
                rows.sort_by(|a, b| {
                    b["pinnedAt"]
                        .as_i64()
                        .unwrap_or(0)
                        .cmp(&a["pinnedAt"].as_i64().unwrap_or(0))
                        .then_with(|| b["updatedAt"].as_i64().cmp(&a["updatedAt"].as_i64()))
                });
                let mut rows_first_pinned = true;
                for task in rows {
                    let id = task["id"].as_str().unwrap_or("").to_string();
                    let menu = id.clone();
                    let context_menu = id.clone();
                    if task["pinnedAt"].is_number() && rows_first_pinned {
                        section = section.child(
                            self.sidebar_grid(format!("tenant-pinned-{key}"), 0, false)
                                .cursor_default()
                                .child(self.tr("Pinned", "已固定")),
                        );
                        rows_first_pinned = false;
                    }
                    let agent = task["target"]["agentId"]
                        .as_str()
                        .and_then(|id| self.agents.iter().find(|a| a.id == id));
                    let glyph = agent
                        .and_then(|a| a.icon.clone())
                        .map(|url| {
                            img(SharedString::from(url))
                                .size(px(l.sidebar.icon))
                                .into_any_element()
                        })
                        .unwrap_or_else(|| {
                            icon("chat.svg", l.sidebar.icon)
                                .text_color(self.theme.subtle)
                                .into_any_element()
                        });
                    section = section.child(
                        self.sidebar_grid(
                            format!("remote-{id}"),
                            0,
                            self.active == id && self.page == Page::Chat,
                        )
                        .mt(px(l.sidebar.row_gap))
                        .child(glyph)
                        .child(
                            div().flex_1().min_w_0().truncate().child(
                                task["title"]
                                    .as_str()
                                    .filter(|t| !t.is_empty())
                                    .unwrap_or("New chat")
                                    .to_string(),
                            ),
                        )
                        .child(
                            self.sidebar_action(format!("remote-menu-{id}"), "more.svg")
                                .opacity(0.)
                                .group_hover("sidebar-row", |d| d.opacity(1.))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    cx.stop_propagation();
                                    s.popup = Some(Popup::Session(menu.clone()));
                                    cx.notify()
                                })),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |s, _, _, cx| {
                                s.popup = Some(Popup::Session(context_menu.clone()));
                                cx.notify()
                            }),
                        )
                        .on_click(
                            cx.listener(move |s, _, w, cx| s.open_remote_task(id.clone(), w, cx)),
                        ),
                    );
                }
                if let Some(error) = self.openma.tenant_errors.get(&key) {
                    let retry = scope.clone();
                    section = section.child(
                        div()
                            .px_3()
                            .py_2()
                            .text_size(px(11.))
                            .text_color(self.theme.danger)
                            .child(error.clone())
                            .child(
                                self.button(format!("tenant-retry-{id}"), self.tr("Retry", "重试"))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.refresh_openma(Some(retry.clone()), cx)
                                    })),
                            ),
                    );
                } else if self.openma.loading.contains(&format!("tasks:{key}")) {
                    section = section.child(
                        div()
                            .px_3()
                            .py_2()
                            .text_size(px(11.))
                            .text_color(self.theme.subtle)
                            .child(self.tr("Loading…", "加载中…")),
                    );
                }
            }
            sections = sections.child(section);
        }
        sections
    }
    fn render_openma_target_menu(&self, scope: &OpenmaScope, cx: &Context<Self>) -> Div {
        let key = scope_key(scope);
        let mut menu = div()
            .mx_2()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(self.theme.border)
            .bg(self.theme.bg);
        if let Some(catalog) = self.openma.catalogs.get(&key) {
            let targets = remote_targets(scope, catalog);
            if targets.is_empty() {
                menu = menu.child(
                    div()
                        .p_2()
                        .text_size(px(11.))
                        .text_color(self.theme.subtle)
                        .child(self.tr("No agents available", "没有可用智能体")),
                );
            }
            for (target, offline) in targets {
                let label = format!(
                    "{} · {} · {}{}",
                    target["runtimeName"].as_str().unwrap_or(""),
                    target["environmentName"].as_str().unwrap_or(""),
                    target["agentName"].as_str().unwrap_or(""),
                    if offline { " · Offline" } else { "" }
                );
                let id = format!("target-{}-{}", target["environmentId"], target["agentId"]);
                menu = menu.child(
                    self.row(id, label, false)
                        .when(offline, |d| d.opacity(0.4))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if !offline {
                                s.draft_openma_target(target.clone(), w, cx);
                            }
                        })),
                );
            }
        }
        if self.openma.loading.contains(&format!("catalog:{key}")) {
            menu = menu.child(
                div()
                    .p_2()
                    .text_size(px(11.))
                    .text_color(self.theme.subtle)
                    .child(self.tr("Loading agents…", "正在加载智能体…")),
            );
        }
        if let Some(error) = self.openma.catalog_errors.get(&key) {
            menu = menu.child(
                div()
                    .p_2()
                    .text_size(px(11.))
                    .text_color(self.theme.danger)
                    .child(error.clone()),
            );
        }
        let scope = scope.clone();
        menu.child(
            self.button(format!("target-refresh-{key}"), self.tr("Refresh", "刷新"))
                .on_click(cx.listener(move |s, _, _, cx| s.load_openma_catalog(scope.clone(), cx))),
        )
    }
    pub(super) fn render_openma_chat(&self, cx: &Context<Self>) -> Div {
        let snapshot = self.openma.snapshots.get(&self.active);
        let task = snapshot
            .map(|s| &s["task"])
            .or_else(|| self.openma.rows.iter().find(|r| r["id"] == self.active));
        let target = self
            .openma
            .drafts
            .get(&self.active)
            .or_else(|| task.map(|t| &t["target"]));
        let draft = self.openma.drafts.contains_key(&self.active);
        let chat = self.chats.get(&self.active);
        let running = task.is_some_and(|t| t["status"] == "running");
        let mut col = div().flex().flex_col().flex_1().min_w_0().h_full();
        let mut header = div()
            .h(px(self.layout().shell.header_height))
            .px_4()
            .flex()
            .items_center()
            .gap_2()
            .when(!self.sidebar, |d| {
                d.child(
                    self.button("remote-sidebar", "☰")
                        .ml(px(86.))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.sidebar = true;
                            cx.notify()
                        })),
                )
            })
            .child(
                div().flex_1().text_size(px(14.)).truncate().child(
                    task.and_then(|t| t["title"].as_str())
                        .unwrap_or("")
                        .to_string(),
                ),
            );
        if running {
            header = header.child(
                self.button("remote-stop", self.tr("Stop", "停止"))
                    .on_click(cx.listener(|s, _, _, cx| s.interrupt_openma(cx))),
            );
        }
        if let Some(task) = task {
            let id = task["id"].as_str().unwrap_or("").to_string();
            let title = task["title"].as_str().unwrap_or("").to_string();
            header = header.child(
                self.button("remote-rename", self.tr("Rename", "重命名"))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.popup = Some(Popup::Rename(id.clone()));
                        s.form.update(cx, |i, cx| i.set_text(&title, cx));
                        w.focus(&s.form.read(cx).focus);
                        cx.notify()
                    })),
            );
        }
        if !draft {
            header = header.child(
                self.button(
                    "remote-details",
                    self.tr("Files and environment", "文件与环境"),
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    s.openma.side_panel = !s.openma.side_panel;
                    if s.openma.side_panel {
                        s.load_openma_details(cx);
                    }
                    cx.notify()
                })),
            );
        }
        col = col.child(header);
        let mut transcript = div()
            .id("remote-transcript")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        if chat.is_none_or(|c| c.messages.is_empty()) {
            transcript = transcript.child(self.render_home(cx));
        } else if let Some(chat) = chat {
            transcript = transcript.child(self.render_transcript(chat, cx));
        }
        col = col.child(transcript);
        let mut footer = div()
            .max_w(px(768.))
            .mx_auto()
            .w_full()
            .px_4()
            .pb_4()
            .flex()
            .flex_col()
            .gap_2();
        if let Some(snapshot) = snapshot {
            if snapshot["connection"] != "online" {
                footer = footer.child(
                    div()
                        .text_size(px(11.))
                        .text_color(self.theme.subtle)
                        .child(
                            snapshot["error"]
                                .as_str()
                                .unwrap_or(if snapshot["connection"] == "connecting" {
                                    "Connecting…"
                                } else {
                                    "Reconnecting…"
                                })
                                .to_string(),
                        ),
                );
            }
            if let Some(ask) = snapshot["projection"]["row"]["pendingAsks"]
                .as_array()
                .and_then(|a| a.first())
            {
                footer = footer.child(self.render_openma_ask(ask, cx));
            }
            if task.is_some_and(|t| t["provider"] == "cursor-cloud") {
                footer = footer.child(self.render_openma_queue(snapshot, cx));
            }
            if let Some(url) = task.and_then(|t| {
                t["cursor"]["prUrl"]
                    .as_str()
                    .or(t["cursor"]["url"].as_str())
            }) {
                let url = url.to_owned();
                footer = footer.child(
                    self.button(
                        "cursor-run-link",
                        self.tr("Open run / pull request", "打开运行记录 / Pull Request"),
                    )
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
                );
            }
        }
        if draft && target.is_some_and(|t| !t["cursor"].is_null()) {
            footer = footer.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        self.openma_field(
                            self.tr("Repository", "仓库"),
                            self.openma.cursor_repo.clone(),
                        )
                        .flex_1(),
                    )
                    .child(
                        self.openma_field(
                            self.tr("Branch", "分支"),
                            self.openma.cursor_branch.clone(),
                        )
                        .flex_1(),
                    ),
            );
        }
        let disabled = self.openma.sending.contains(&self.active)
            || task.is_some_and(|t| t["status"] == "terminated");
        let mut compose = div()
            .p_3()
            .rounded_xl()
            .border_1()
            .border_color(self.theme.border)
            .bg(self.theme.panel)
            .child(self.input.clone());
        let label = target
            .map(|t| {
                format!(
                    "{} · {} · {}",
                    t["runtimeName"].as_str().unwrap_or(""),
                    t["environmentName"].as_str().unwrap_or(""),
                    t["agentName"].as_str().unwrap_or("")
                )
            })
            .unwrap_or_default();
        let mut bar = div().mt_2().flex().items_center().gap_2().child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(11.))
                .text_color(self.theme.muted)
                .child(label),
        );
        if draft {
            bar = bar.child(
                self.button("remote-local", self.tr("Local", "本机"))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.openma.drafts.remove(&s.active);
                        cx.notify()
                    })),
            );
        }
        bar = bar.child(
            self.button(
                "remote-send",
                if disabled {
                    self.tr("Sending…", "发送中…")
                } else if running && task.is_some_and(|t| t["provider"] == "cursor-cloud") {
                    self.tr("Queue", "排队")
                } else {
                    self.tr("Send", "发送")
                },
            )
            .bg(self.theme.fg)
            .text_color(self.theme.bg)
            .when(disabled, |d| d.opacity(0.4))
            .on_click(cx.listener(move |s, _, _, cx| {
                if !disabled {
                    s.send_openma(cx)
                }
            })),
        );
        compose = compose.child(bar);
        footer = footer.child(compose);
        let col = col.child(footer);
        if self.openma.side_panel && !draft {
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(col)
                .child(self.render_openma_details(cx))
        } else {
            col
        }
    }
    fn render_openma_ask(&self, pending: &Value, cx: &Context<Self>) -> Div {
        let ask = &pending["ask"];
        let request = ask["requestId"].as_str().unwrap_or("").to_string();
        let mut card = div()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(self.theme.border)
            .bg(self.theme.panel);
        if pending["kind"] == "permission" {
            card = card
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(12.))
                        .child(
                            ask["presentation"]["title"]
                                .as_str()
                                .or(ask["toolCall"]["title"].as_str())
                                .unwrap_or("Tool approval")
                                .to_string(),
                        ),
                )
                .child(
                    div()
                        .mt_1()
                        .text_size(px(11.))
                        .text_color(self.theme.muted)
                        .child(
                            ask["presentation"]["reason"]
                                .as_str()
                                .unwrap_or("")
                                .to_string(),
                        ),
                );
            let mut buttons = div().mt_2().flex().flex_wrap().gap_2();
            for option in ask["options"].as_array().into_iter().flatten() {
                let request = request.clone();
                let id = option["optionId"].as_str().unwrap_or("").to_string();
                let response = if pending["openmaResponse"] == "runtime_permission" {
                    json!({"type":"custom_result","text":json!({"outcome":{"outcome":"selected","optionId":id}}).to_string()})
                } else {
                    json!({"type":"confirmation","result":id})
                };
                buttons = buttons.child(
                    self.button(
                        format!("remote-permission-{id}"),
                        option["name"].as_str().unwrap_or(&id).to_string(),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.respond_openma(request.clone(), response.clone(), cx)
                    })),
                );
            }
            card.child(buttons)
        } else {
            let submit = request.clone();
            card = card
                .child(
                    div().text_size(px(12.)).child(
                        ask["message"]
                            .as_str()
                            .unwrap_or("Requested result")
                            .to_string(),
                    ),
                )
                .child(
                    div()
                        .mt_1()
                        .text_size(px(11.))
                        .text_color(self.theme.muted)
                        .child(
                            ask["fields"][0]["description"]
                                .as_str()
                                .unwrap_or("")
                                .to_string(),
                        ),
                )
                .child(self.openma_field(self.tr("Reply", "回复"), self.openma.reply.clone()));
            card.child(div().mt_2().flex().gap_2().child(self.button("remote-reply",self.tr("Submit","提交")).on_click(cx.listener(move|s,_,_,cx|{let text=s.openma.reply.read(cx).text();if !text.trim().is_empty(){s.respond_openma(submit.clone(),json!({"type":"custom_result","text":text,"isError":false}),cx);}}))).child(self.button("remote-reply-cancel",self.tr("Cancel","取消")).on_click(cx.listener(move|s,_,_,cx|s.respond_openma(request.clone(),json!({"type":"custom_result","text":"User declined to provide a result","isError":true}),cx)))))
        }
    }
    fn begin_openma_queue_edit(
        &mut self,
        owner: String,
        turn: String,
        text: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.new(|cx| TextInput::new("", false, cx));
        editor.update(cx, |input, cx| {
            input.set_text(text.clone(), cx);
            input.font_size = 12.;
            input.min_height = 26.;
            input.max_height = 26.;
            input.foreground = self.theme.fg;
            input.hint = self.theme.subtle;
        });
        let session = owner.clone();
        let id = turn.clone();
        cx.subscribe(&editor, move |s, _, event, cx| {
            if matches!(event, InputEvent::Submit { .. }) {
                s.save_openma_queue_edit(&session, &id, cx)
            } else {
                cx.notify()
            }
        })
        .detach();
        w.focus(&editor.read(cx).focus);
        self.openma.queue_edits.insert(
            (owner, turn),
            OpenmaQueueEdit {
                editor,
                host_text: text,
            },
        );
        cx.notify();
    }
    fn save_openma_queue_edit(&mut self, owner: &str, turn: &str, cx: &mut Context<Self>) {
        let key = (owner.to_string(), turn.to_string());
        let Some(edit) = self.openma.queue_edits.get(&key) else {
            return;
        };
        let text = edit.editor.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.openma.queue_edits.remove(&key);
        self.update_openma_queue(
            json!({"session_id":owner,"action":"update","turn_id":turn,"text":text}),
            cx,
        );
    }
    pub(super) fn update_openma_queue(&mut self, command: Value, cx: &mut Context<Self>) {
        if let Some(tasks) = self.openma.tasks.clone() {
            match tasks.update_prompt_queue(&command) {
                Ok(()) => {
                    if let Some(id) = command["session_id"].as_str() {
                        if let Ok(snapshot) = tasks.snapshot(id) {
                            self.apply_openma_snapshot(snapshot, cx)
                        }
                    }
                }
                Err(error) => {
                    self.notice = Some(format!("Could not update queued message: {error}"))
                }
            }
        }
        cx.notify();
    }
    fn render_openma_queue(&self, snapshot: &Value, cx: &Context<Self>) -> Div {
        let prompts = snapshot["projection"]["row"]["queuedPrompts"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if prompts.is_empty() {
            return div();
        }
        let owner = snapshot["task"]["id"]
            .as_str()
            .unwrap_or(&self.active)
            .to_string();
        let radius = self.layout().composer.radius;
        let mut cap = div()
            .mx(px(radius))
            .flex()
            .flex_col()
            .h(px(prompts.len() as f32 * 36.))
            .flex_shrink_0()
            .overflow_hidden()
            .rounded_t(px(radius))
            .border_1()
            .border_color(crate::theme::alpha(self.theme.border, 0.6))
            .bg(self.theme.panel);
        for (index, prompt) in prompts.iter().enumerate() {
            let turn = prompt["turn_id"].as_str().unwrap_or("").to_string();
            let text = prompt["text"].as_str().unwrap_or("").to_string();
            let mut row = div()
                .id(SharedString::from(format!("remote-queued-{turn}")))
                .h(px(36.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(10.))
                .px_4()
                .text_size(px(12.))
                .child(icon("grip-vertical.svg", 16.).text_color(self.theme.subtle));
            if let Some(edit) = self.openma.queue_edits.get(&(owner.clone(), turn.clone())) {
                let empty = edit.editor.read(cx).text().trim().is_empty();
                let session = owner.clone();
                let id = turn.clone();
                row = row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(28.))
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(28.))
                                .px_2()
                                .border_1()
                                .border_color(self.theme.border)
                                .rounded_md()
                                .bg(self.theme.bg)
                                .child(edit.editor.clone()),
                        )
                        .child(
                            self.button(format!("remote-queue-save-{turn}"), "Save")
                                .h(px(24.))
                                .when(empty, |d| d.opacity(0.5).cursor_default())
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if !empty {
                                        s.save_openma_queue_edit(&session, &id, cx)
                                    }
                                })),
                        ),
                );
            } else {
                row = row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(self.theme.muted)
                        .child(text.clone()),
                );
                for (offset, asset) in [(-1_i32, "arrow-up.svg"), (1, "arrow-down.svg")] {
                    let target = index as i32 + offset;
                    if target < 0 || target >= prompts.len() as i32 {
                        continue;
                    }
                    let session = owner.clone();
                    let mut ids = prompts
                        .iter()
                        .map(|p| p["turn_id"].clone())
                        .collect::<Vec<_>>();
                    ids.swap(index, target as usize);
                    row = row.child(
                        self.button(format!("remote-queue-move-{turn}-{offset}"), "")
                            .size(px(24.))
                            .p_0()
                            .child(icon(asset, 14.))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.update_openma_queue(
                                    json!({"session_id":session,"action":"reorder","turn_ids":ids}),
                                    cx,
                                )
                            })),
                    );
                }
                let session = owner.clone();
                let id = turn.clone();
                row = row.child(
                    self.button(format!("remote-queue-edit-{turn}"), "")
                        .size(px(24.))
                        .p_0()
                        .child(icon("pencil.svg", 14.))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.begin_openma_queue_edit(
                                session.clone(),
                                id.clone(),
                                text.clone(),
                                w,
                                cx,
                            )
                        })),
                );
                let session = owner.clone();
                let id = turn.clone();
                row = row.child(
                    self.button(format!("remote-queue-remove-{turn}"), "")
                        .size(px(24.))
                        .p_0()
                        .child(icon("trash.svg", 14.))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.update_openma_queue(
                                json!({"session_id":session,"action":"remove","turn_id":id}),
                                cx,
                            )
                        })),
                );
            }
            cap = cap.child(row);
        }
        cap
    }
    pub(super) fn rename_openma(&mut self, id: &str, title: &str, cx: &mut Context<Self>) -> bool {
        if !self.openma.rows.iter().any(|r| r["id"] == id) {
            return false;
        }
        self.update_openma_task(id.into(), json!({"title":title}), cx);
        self.popup = None;
        true
    }
}
impl Backchat {
    fn load_openma_details(&mut self, cx: &mut Context<Self>) {
        let Some(tasks) = self.openma.tasks.clone() else {
            return;
        };
        let id = self.active.clone();
        if self.openma.loading.insert(format!("files:{id}")) {
            let tasks = tasks.clone();
            let task = id.clone();
            self.openma.spawn(async move {
                OpenmaResult::Files {
                    result: tasks.files(&task).await.map_err(|e| e.to_string()),
                    task,
                }
            });
        }
        if self.openma.loading.insert(format!("environment:{id}")) {
            self.openma.spawn(async move {
                OpenmaResult::Environment {
                    result: tasks.environment(&id).await.map_err(|e| e.to_string()),
                    task: id,
                }
            });
        }
        cx.notify();
    }
    fn preview_openma_file(&mut self, file: String, cx: &mut Context<Self>) {
        let Some(tasks) = self.openma.tasks.clone() else {
            return;
        };
        let task = self.active.clone();
        self.openma.previews.remove(&task);
        self.openma.loading.insert(format!("preview:{task}"));
        self.openma.spawn(async move {
            OpenmaResult::Preview {
                result: tasks
                    .preview_file(&task, &file)
                    .await
                    .map_err(|e| e.to_string()),
                task,
            }
        });
        cx.notify();
    }
    fn download_openma_file(&mut self, file: Value, cx: &mut Context<Self>) {
        let Some(tasks) = self.openma.tasks.clone() else {
            return;
        };
        let id = self.active.clone();
        let Some(file_id) = file["id"].as_str().map(str::to_owned) else {
            return;
        };
        let name = file["name"].as_str().unwrap_or("download");
        let chooser = cx.prompt_for_new_path(&self.cwd, Some(name));
        cx.spawn(async move |weak, cx| match chooser.await {
            Ok(Ok(Some(path))) => {
                weak.update(cx, |s, _| {
                    s.openma.spawn(async move {
                        OpenmaResult::Action(
                            async {
                                let file = tasks.read_file(&id, &file_id).await?;
                                tokio::fs::write(&path, &file.bytes).await?;
                                Ok::<_, anyhow::Error>(())
                            }
                            .await
                            .map_err(|e| format!("Could not save the remote file: {e:#}")),
                        )
                    })
                })
                .ok();
            }
            Ok(Err(e)) => {
                weak.update(cx, |s, cx| {
                    s.notice = Some(format!("Could not choose a download location: {e:#}"));
                    cx.notify()
                })
                .ok();
            }
            _ => {}
        })
        .detach();
    }
    fn render_openma_details(&self, cx: &Context<Self>) -> Div {
        let id = &self.active;
        let mut content = div().p_3().flex().flex_col().gap_3();
        if let Some(environment) = self.openma.environments.get(id) {
            content = content.child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.tr("Environment", "环境")),
            );
            for (index, checkout) in environment["checkouts"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let mut card = div()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(self.theme.border)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_size(px(11.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(checkout["path"].as_str().unwrap_or("").to_string()),
                    );
                if let Some(url) = checkout["repositoryUrl"].as_str() {
                    card = card.child(div().text_color(self.theme.muted).child(url.to_string()));
                }
                if checkout["state"] == "live" {
                    card = card
                        .child(div().text_color(self.theme.muted).child(format!(
                                "{} · {}",
                                checkout["branch"].as_str().unwrap_or("Detached HEAD"),
                                checkout["headSha"]
                                    .as_str()
                                    .unwrap_or("")
                                    .chars()
                                    .take(10)
                                    .collect::<String>()
                            )))
                        .child(div().child(format!(
                                "{} files · +{} −{}",
                                checkout["changes"]["files"]
                                    .as_array()
                                    .map(Vec::len)
                                    .unwrap_or(0),
                                checkout["changes"]["insertions"],
                                checkout["changes"]["deletions"]
                            )));
                    for change in checkout["changes"]["files"]
                        .as_array()
                        .into_iter()
                        .flatten()
                    {
                        card = card.child(div().text_color(self.theme.muted).child(format!(
                            "{} {}",
                            change["status"].as_str().unwrap_or(""),
                            change["path"].as_str().unwrap_or("")
                        )));
                    }
                    for review in checkout["reviews"].as_array().into_iter().flatten() {
                        let url = review["url"].as_str().unwrap_or("").to_string();
                        card = card.child(
                            self.button(
                                format!("review-{index}-{}", review["number"]),
                                format!(
                                    "{} #{} · {} · {}",
                                    review["kind"].as_str().unwrap_or(""),
                                    review["number"],
                                    review["state"].as_str().unwrap_or(""),
                                    review["checks"].as_str().unwrap_or("")
                                ),
                            )
                            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
                        );
                    }
                } else if checkout["state"] == "configured" {
                    let revision = &checkout["configuredRevision"];
                    card = card.child(div().text_color(self.theme.subtle).child(format!(
                            "{} {}",
                            self.tr("Configured revision:", "配置的版本："),
                            revision["name"]
                                .as_str()
                                .or(revision["sha"].as_str())
                                .unwrap_or("—")
                        )));
                } else {
                    card = card.child(
                        div()
                            .text_color(self.theme.subtle)
                            .child(self.tr("Unavailable", "无法读取")),
                    );
                }
                content = content.child(card);
            }
        }
        content = content.child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .child(self.tr("Files", "文件")),
        );
        if let Some(files) = self.openma.files.get(id) {
            if files.is_empty() {
                content = content.child(
                    div()
                        .text_size(px(11.))
                        .text_color(self.theme.subtle)
                        .child(self.tr("No files in this task", "此任务暂无文件")),
                );
            }
            for file in files {
                let key = file["id"].as_str().unwrap_or("").to_string();
                let open = key.clone();
                let save = file.clone();
                content = content.child(
                    self.row(format!("remote-file-{key}"), "", false)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(file["name"].as_str().unwrap_or(&key).to_string()),
                        )
                        .child(self.button(format!("remote-save-{key}"), "↓").on_click(
                            cx.listener(move |s, _, _, cx| {
                                cx.stop_propagation();
                                s.download_openma_file(save.clone(), cx)
                            }),
                        ))
                        .on_click(
                            cx.listener(move |s, _, _, cx| s.preview_openma_file(open.clone(), cx)),
                        ),
                );
            }
        }
        for kind in ["environment", "files", "preview"] {
            let key = format!("{kind}:{id}");
            if self.openma.loading.contains(&key) {
                content = content.child(
                    div()
                        .text_size(px(11.))
                        .text_color(self.theme.subtle)
                        .child(format!("Loading {kind}…")),
                );
            }
            if let Some(error) = self.openma.detail_errors.get(&key) {
                content = content.child(
                    div()
                        .text_size(px(11.))
                        .text_color(self.theme.danger)
                        .child(error.clone()),
                );
            }
        }
        if let Some(preview) = self.openma.previews.get(id) {
            content = content.child(
                div()
                    .border_t_1()
                    .border_color(self.theme.border)
                    .pt_3()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(preview["file"]["name"].as_str().unwrap_or("").to_string()),
            );
            if let Some(text) = preview["text"].as_str() {
                content = content.child(
                    div()
                        .text_size(px(11.))
                        .font_family("Menlo")
                        .child(text.to_string()),
                );
            } else if let Some(data) = preview["dataUrl"].as_str() {
                content = content.child(crate::markdown::render(
                    &format!("![Preview]({data})"),
                    self.theme,
                ));
            } else {
                content = content.child(
                    div()
                        .text_size(px(11.))
                        .text_color(self.theme.subtle)
                        .child(self.tr(
                            "Preview is not available for this file type.",
                            "此文件类型暂不支持预览。",
                        )),
                );
            }
            let file = preview["file"].clone();
            content = content.child(
                self.button("remote-download-preview", self.tr("Download", "下载"))
                    .on_click(
                        cx.listener(move |s, _, _, cx| s.download_openma_file(file.clone(), cx)),
                    ),
            );
        }
        div()
            .w(px(320.))
            .min_w(px(200.))
            .max_w(relative(0.45))
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(self.theme.border)
            .child(
                div()
                    .h(px(self.layout().shell.header_height))
                    .px_3()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .child(self.tr("Task details", "任务详情")),
                    )
                    .child(
                        self.button("remote-details-refresh", "↻")
                            .on_click(cx.listener(|s, _, _, cx| s.load_openma_details(cx))),
                    )
                    .child(
                        self.button("remote-details-close", "×")
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.openma.side_panel = false;
                                cx.notify()
                            })),
                    ),
            )
            .child(
                div()
                    .id("remote-details-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(content),
            )
    }
}
impl Backchat {
    pub(super) fn openma_session_menu(&self, id: &str, cx: &Context<Self>) -> Option<Div> {
        let task = self.openma.rows.iter().find(|r| r["id"] == id)?;
        let rename = id.to_string();
        let title = task["title"].as_str().unwrap_or("").to_string();
        let pin = id.to_string();
        let pinned = !task["pinnedAt"].is_null();
        let copy = id.to_string();
        let archive = id.to_string();
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    self.row("remote-menu-rename", self.tr("Rename", "重命名"), false)
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.show_form(Popup::Rename(rename.clone()), title.clone(), w, cx)
                        })),
                )
                .child(div().h(px(1.)).bg(self.theme.border))
                .child(
                    self.row(
                        "remote-menu-pin",
                        if pinned {
                            self.tr("Unpin", "取消置顶")
                        } else {
                            self.tr("Pin", "置顶")
                        },
                        false,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.update_openma_task(pin.clone(), json!({"pinned":!pinned}), cx);
                        s.popup = None;
                    })),
                )
                .child(
                    self.row(
                        "remote-menu-copy",
                        self.tr("Copy session ID", "复制会话 ID"),
                        false,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                        s.popup = None;
                        cx.notify()
                    })),
                )
                .child(div().h(px(1.)).bg(self.theme.border))
                .child(
                    self.row("remote-menu-archive", self.tr("Archive", "归档"), false)
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.request_archive_sessions(vec![archive.clone()], false, w, cx);
                            s.popup = None;
                        })),
                ),
        )
    }
    pub(super) fn render_openma_search(&self, query: &str, cx: &Context<Self>) -> Div {
        let mut out = div().flex().flex_col().gap_1();
        let Some(tasks) = &self.openma.tasks else {
            return out;
        };
        let hits = if query.trim().chars().count() >= 2 {
            match tasks.search(query, 20) {
                Ok(hits) => hits,
                Err(e) => {
                    return out.child(
                        div()
                            .text_color(self.theme.danger)
                            .text_size(px(11.))
                            .child(e.to_string()),
                    );
                }
            }
        } else {
            let mut rows = self.openma.rows.clone();
            rows.sort_by(|a, b| b["updatedAt"].as_i64().cmp(&a["updatedAt"].as_i64()));
            rows.into_iter()
                .filter(|r| r["archivedAt"].is_null())
                .take(10)
                .map(|task| json!({"task":task,"snippet":""}))
                .collect()
        };
        for (index, hit) in hits.into_iter().enumerate() {
            let id = hit["task"]["id"].as_str().unwrap_or("").to_string();
            out = out.child(
                self.row(
                    format!("remote-search-{index}"),
                    hit["task"]["title"]
                        .as_str()
                        .unwrap_or("New chat")
                        .to_string(),
                    false,
                )
                .h_auto()
                .py_2()
                .flex_col()
                .items_start()
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(self.theme.subtle)
                        .child(
                            hit["snippet"]
                                .as_str()
                                .unwrap_or("")
                                .replace(['\u{2068}', '\u{2069}'], ""),
                        ),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(self.theme.subtle)
                        .child(format!(
                            "{} · {}",
                            hit["task"]["target"]["runtimeName"].as_str().unwrap_or(""),
                            hit["task"]["target"]["environmentName"]
                                .as_str()
                                .unwrap_or("")
                        )),
                )
                .on_click(cx.listener(move |s, _, w, cx| s.open_remote_task(id.clone(), w, cx))),
            );
        }
        out
    }
    pub(super) fn render_archived_settings(&self, cx: &Context<Self>) -> Div {
        let local = self.store.as_ref().map(|s| s.list_archived_sessions());
        let mut error = None;
        let mut rows=match local{Some(Ok(rows))=>rows.into_iter().map(|r|json!({"id":r.id,"title":r.title,"detail":format!("{} · {}",r.agent_id,r.cwd),"archivedAt":r.archived_at,"remote":false})).collect::<Vec<_>>(),Some(Err(e))=>{error=Some(e.to_string());vec![]},None=>vec![]};
        rows.extend(self.openma.rows.iter().filter(|r|!r["archivedAt"].is_null()).map(|r|json!({"id":r["id"],"title":r["title"],"archivedAt":r["archivedAt"],"detail":format!("{} · {}",r["target"]["runtimeName"].as_str().unwrap_or(""),r["target"]["environmentName"].as_str().unwrap_or("")),"remote":true})));
        rows.sort_by(|a, b| b["archivedAt"].as_i64().cmp(&a["archivedAt"].as_i64()));
        let mut content=div().max_w(px(920.)).w_full().mx_auto().p_6().flex().flex_col().gap_5().child(div().text_size(px(24.)).font_weight(FontWeight::SEMIBOLD).child(self.tr("Archived chats","已归档对话"))).child(div().text_size(px(12.)).text_color(self.theme.muted).child("Restore returns a session to the sidebar. Delete permanently removes the chat history and any files under its session directory — this can't be undone."));
        if !self.openma.state["workspaces"]
            .as_array()
            .is_none_or(Vec::is_empty)
        {
            content=content.child(div().text_size(px(12.)).text_color(self.theme.subtle).child("OpenMA archives are saved on this desktop. Remote tasks keep running and can be restored here."));
        }
        if let Some(error) = error {
            content = content.child(
                div()
                    .text_size(px(12.))
                    .text_color(self.theme.danger)
                    .child(format!("Could not load archived chats: {error}")),
            );
        } else if rows.is_empty() {
            content = content.child(
                div()
                    .px_3()
                    .py_8()
                    .rounded_xl()
                    .border_1()
                    .border_color(self.theme.border)
                    .text_center()
                    .text_size(px(12.))
                    .text_color(self.theme.subtle)
                    .child("No archived sessions."),
            );
        } else {
            let mut list = div()
                .rounded_xl()
                .border_1()
                .border_color(self.theme.border)
                .overflow_hidden();
            for (index, row) in rows.iter().enumerate() {
                let id = row["id"].as_str().unwrap_or("").to_string();
                let restore = id.clone();
                let delete = id.clone();
                let remote = row["remote"] == true;
                let confirming = self.openma.archive_confirm.as_deref() == Some(&id);
                let busy = self.openma.loading.contains(&format!("update:{id}"));
                let stamp = row["archivedAt"]
                    .as_i64()
                    .and_then(chrono::DateTime::from_timestamp_millis)
                    .map(|d| {
                        d.with_timezone(&chrono::Local)
                            .format("%Y/%m/%d %H:%M")
                            .to_string()
                    })
                    .unwrap_or_default();
                let mut item = div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .min_h(px(40.))
                    .px_3()
                    .py_2()
                    .when(index > 0, |d| {
                        d.border_t_1().border_color(self.theme.border)
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div().text_size(px(12.)).truncate().child(
                                    row["title"]
                                        .as_str()
                                        .filter(|s| !s.is_empty())
                                        .unwrap_or(&id)
                                        .to_string(),
                                ),
                            )
                            .child(
                                div()
                                    .mt_1()
                                    .text_size(px(11.))
                                    .text_color(self.theme.subtle)
                                    .truncate()
                                    .child(format!(
                                        "{} · 归档于 {stamp}",
                                        row["detail"].as_str().unwrap_or("")
                                    )),
                            ),
                    )
                    .child(
                        self.button(format!("archive-restore-{id}"), "恢复")
                            .when(busy, |d| d.opacity(0.4))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if busy {
                                    return;
                                }
                                if remote {
                                    s.update_openma_task(
                                        restore.clone(),
                                        json!({"archived":false}),
                                        cx,
                                    );
                                } else if let Some(store) = &s.store {
                                    match store.unarchive_session(&restore) {
                                        Ok(_) => s.refresh(),
                                        Err(e) => s.notice = Some(e.to_string()),
                                    }
                                }
                                cx.notify()
                            })),
                    );
                if !remote {
                    item = item.child(
                        self.button(
                            format!("archive-delete-{id}"),
                            if confirming {
                                "确认删除"
                            } else {
                                "彻底删除"
                            },
                        )
                        .text_color(if confirming {
                            self.theme.bg
                        } else {
                            self.theme.danger
                        })
                        .when(confirming, |d| d.bg(self.theme.danger))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if s.openma.archive_confirm.as_deref() != Some(&delete) {
                                s.openma.archive_confirm = Some(delete.clone());
                                cx.notify();
                                return;
                            }
                            if let Some(store) = &s.store {
                                match store.delete_session(&delete) {
                                    Ok(()) => {
                                        s.scheduler.cleanup(&delete);
                                        s.command(Command::Close {
                                            local_id: delete.clone(),
                                        });
                                        s.chats.remove(&delete);
                                        s.refresh();
                                        s.openma.archive_confirm = None;
                                    }
                                    Err(e) => s.notice = Some(e.to_string()),
                                }
                            }
                            cx.notify()
                        })),
                    );
                }
                list = list.child(item);
            }
            content = content.child(list);
        }
        div().flex_1().min_w_0().h_full().pt_6().child(
            div()
                .id("archived-settings-scroll")
                .size_full()
                .overflow_y_scroll()
                .child(content),
        )
    }
}

impl Backchat {
    pub(super) fn load_runtime_locations(&mut self, cx: &mut Context<Self>) {
        if let Some(scope) = self.openma.current_scope() {
            self.load_openma_catalog(scope, cx);
        }
    }
    pub(super) fn runtime_location_label(&self) -> String {
        self.openma
            .drafts
            .get(&self.active)
            .map(|t| {
                format!(
                    "{} · {}",
                    t["runtimeName"].as_str().unwrap_or(""),
                    t["environmentName"].as_str().unwrap_or("")
                )
            })
            .unwrap_or_else(|| self.tr("Local", "本机").into())
    }
    pub(super) fn render_runtime_locations(&self, cx: &Context<Self>) -> Div {
        let signed = self.openma.state["status"] == "signed_in";
        let locked = !self.active.starts_with("draft");
        let scope = self.openma.current_scope();
        let mut menu = div().flex().flex_col().gap_1().child(
            self.row(
                "runtime-account",
                self.tr(
                    if signed {
                        "OpenMA account"
                    } else {
                        "Sign in to OpenMA"
                    },
                    if signed {
                        "OpenMA 账户"
                    } else {
                        "登录 OpenMA"
                    },
                ),
                false,
            )
            .on_click(cx.listener(|s, _, _, cx| {
                s.popup = None;
                s.previous_page = s.page.clone();
                s.page = Page::Settings("openma".into());
                cx.notify();
            })),
        );
        if locked {
            menu = menu.child(
                div()
                    .px_2()
                    .py_2()
                    .text_size(px(11.))
                    .text_color(self.theme.subtle)
                    .child(self.tr(
                        "The runtime location is fixed for this conversation",
                        "此会话的运行位置已固定",
                    )),
            );
        } else {
            menu = menu
                .child(div().h(px(1.)).bg(self.theme.border).my_1())
                .child(
                    self.row("runtime-local", "", false)
                        .child(div().flex_1().child(self.tr("Local", "本机")))
                        .when(!self.openma.drafts.contains_key(&self.active), |d| {
                            d.child(icon("check.svg", 14.).text_color(self.theme.fg))
                        })
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.openma.drafts.remove(&s.active);
                            s.popup = None;
                            cx.notify();
                        })),
                );
            if let Some(scope) = &scope {
                let key = scope_key(scope);
                if let Some(catalog) = self.openma.catalogs.get(&key) {
                    for (target, offline) in remote_targets(scope, catalog) {
                        let selected = self.openma.drafts.get(&self.active).is_some_and(|t| {
                            t["agentId"] == target["agentId"]
                                && t["environmentId"] == target["environmentId"]
                        });
                        let label = format!(
                            "{} · {}\n{}{}",
                            target["runtimeName"].as_str().unwrap_or(""),
                            target["environmentName"].as_str().unwrap_or(""),
                            target["agentName"].as_str().unwrap_or(""),
                            if offline { " · Offline" } else { "" }
                        );
                        menu = menu.child(
                            self.row(
                                format!(
                                    "runtime-target-{}-{}",
                                    target["environmentId"], target["agentId"]
                                ),
                                "",
                                false,
                            )
                            .h(px(44.))
                            .child(div().flex_1().child(label))
                            .when(selected, |d| {
                                d.child(icon("check.svg", 14.).text_color(self.theme.fg))
                            })
                            .when(offline, |d| d.opacity(0.4))
                            .on_click(cx.listener(
                                move |s, _, _, cx| {
                                    if offline {
                                        return;
                                    }
                                    let mut target = target.clone();
                                    if s.openma.state["workspaces"]
                                        .as_array()
                                        .into_iter()
                                        .flatten()
                                        .any(|w| {
                                            w["id"] == target["workspaceId"]
                                                && w["provider"] == "cursor-cloud"
                                        })
                                    {
                                        target["cursor"] = json!({"sourcePath":s.cwd});
                                    }
                                    s.openma.drafts.insert(s.active.clone(), target);
                                    s.popup = None;
                                    cx.notify();
                                },
                            )),
                        );
                    }
                }
                if self.openma.loading.contains(&format!("catalog:{key}")) {
                    menu = menu.child(
                        div()
                            .p_2()
                            .text_color(self.theme.subtle)
                            .child(self.tr("Loading locations…", "正在加载运行位置…")),
                    );
                } else if let Some(error) = self.openma.catalog_errors.get(&key) {
                    menu = menu.child(
                        div()
                            .p_2()
                            .text_color(self.theme.subtle)
                            .child(format!("Locations unavailable: {error}")),
                    );
                }
            }
        }
        if signed {
            menu = menu.child(
                self.row(
                    "runtime-manage",
                    self.tr("Manage resources", "管理资源"),
                    false,
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    s.popup = None;
                    if let Some(account) = &s.openma.account {
                        if let Ok(connection) = account.connection(None) {
                            let _ = std::process::Command::new("open")
                                .arg(connection.base_url)
                                .spawn();
                        }
                    }
                    cx.notify();
                })),
            );
        }
        menu
    }
}

/// Project source Turn fields before rendering the shared ChatTurn surface.
/// Queued Cursor prompts stay in ComposerProgress, never duplicate in transcript.
fn remote_chat_projection(projection:&Value)->Chat {
    let mut chat=Chat::default();chat.history_loaded=true;
    for turn in projection["turns"].as_array().into_iter().flatten(){
        let id=turn["id"].as_str().unwrap_or("");let prompt=turn["promptText"].as_str().unwrap_or("");
        if prompt.is_empty(){begin_control_turn(&mut chat,id);}else{begin_turn(&mut chat,id,prompt,turn.clone());}
        let mut thoughts=backchat_core::thought_timing::ThoughtTiming::default();
        for event in turn["events"].as_array().into_iter().flatten(){
            project(&mut chat,id,event["payload"].clone());
            if let Some(at)=event["receivedAt"].as_i64(){thoughts.observe(backchat_core::turn::thought_message_id(&event["payload"]),at);}
        }
        chat.turn_meta.insert(id.into(),TurnMeta{thoughts,started:turn["startedAt"].as_i64().unwrap_or(0),ended:turn["endedAt"].as_i64(),status:turn["status"].as_str().unwrap_or("").into(),stop_reason:turn["stopReason"].as_str().unwrap_or("").into(),error:turn["errorMessage"].as_str().map(str::to_owned)});
        if turn["status"]=="queued" {chat.queued_ids.push(id.into());}
    }
    chat.running=projection["row"]["activeTurnId"].is_string();
    chat.ready=projection["row"]["status"]!="disposed";
    chat
}
#[cfg(test)]
mod remote_transcript_tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn source_projection_preserves_remote_turn_metadata_and_queue_visibility(){
        let fixtures:Value=serde_json::from_str(include_str!("../../../../fixtures/openma-projection.json")).unwrap();
        for case in fixtures.as_array().unwrap(){
            let projection=&case["expected"];let chat=remote_chat_projection(projection);
            let turns=projection["turns"].as_array().unwrap();
            assert_eq!(chat.messages.iter().filter(|m|m.kind=="user"||m.kind=="control").count(),turns.len(),"{}",case["name"]);
            for turn in turns{let id=turn["id"].as_str().unwrap();let meta=&chat.turn_meta[id];assert_eq!(meta.status,turn["status"].as_str().unwrap());assert_eq!(meta.started,turn["startedAt"].as_i64().unwrap_or(0));assert_eq!(meta.ended,turn["endedAt"].as_i64());assert_eq!(meta.stop_reason,turn["stopReason"].as_str().unwrap_or(""));assert_eq!(meta.error.as_deref(),turn["errorMessage"].as_str());assert_eq!(chat.queued_ids.iter().any(|queued|queued==id),turn["status"]=="queued");}
            assert!(chat.initialized.is_null(),"Remote source exposes no ACP fork capability; never enable local fork");
        }
    }
}

impl Backchat {
    pub(super) fn runtime_menu_entries(&self)->Vec<Value> {
        let signed=self.openma.state["status"]=="signed_in";
        let mut out=vec![json!({"id":"openma-account","value":"openma-account","label":self.translated(if signed{"openma.account"}else{"openma.signIn"}),"plain":true})];
        if self.active.starts_with("draft") {
            out.push(json!({"id":"local","value":self.translated("chat.local"),"label":self.translated("chat.local"),"icon":"monitor.svg","checked":!self.openma.drafts.contains_key(&self.active),"separator":true}));
            if let Some(scope)=self.openma.current_scope() {
                let key=scope_key(&scope);
                let targets=self.openma.catalogs.get(&key).map(|catalog|remote_targets(&scope,catalog)).unwrap_or_default();
                for (target,offline) in &targets {
                    out.push(json!({"id":format!("{}:{}",target["environmentId"],target["agentId"]),"value":format!("{} {} {}",target["runtimeName"].as_str().unwrap_or(""),target["environmentName"].as_str().unwrap_or(""),target["agentName"].as_str().unwrap_or("")),"label":format!("{} · {}",target["runtimeName"].as_str().unwrap_or(""),target["environmentName"].as_str().unwrap_or("")),"hint":format!("{}{}",target["agentName"].as_str().unwrap_or(""),if *offline{" · Offline"}else{""}),"icon":if target["kind"]=="cloud"{"cloud.svg"}else{"server.svg"},"disabled":offline,"checked":self.openma.drafts.get(&self.active).is_some_and(|v|v["agentId"]==target["agentId"]&&v["environmentId"]==target["environmentId"]),"target":target}));
                }
                if signed && targets.is_empty() {
                    out.push(json!({"id":"locations-status","value":"locations-status","label":if self.openma.loading.contains(&format!("catalog:{key}")){self.translated("openma.loadingLocations")}else if self.openma.catalog_errors.contains_key(&key){self.translated("openma.locationsUnavailable")}else{self.translated("openma.noLocations")},"disabled":true,"plain":true}));
                }
            }
        } else {out.push(json!({"id":"fixed-location","headingOnly":true,"label":self.translated("openma.fixedLocation")}));}
        if signed {out.push(json!({"id":"openma-manage","value":"openma-manage","label":self.translated("openma.manageResources"),"plain":true}));}
        out
    }
    pub(super) fn select_runtime_menu_entry(&mut self,entry:&Value,cx:&mut Context<Self>) {
        match entry["id"].as_str().unwrap_or("") {
            "openma-account"=>{self.previous_page=self.page.clone();self.page=Page::Settings("openma".into());}
            "openma-manage"=>{if let Some(account)=&self.openma.account {if let Ok(connection)=account.connection(None){let _=std::process::Command::new("open").arg(connection.base_url).spawn();}}}
            "local" if self.active.starts_with("draft")=>{self.openma.drafts.remove(&self.active);}
            _ if self.active.starts_with("draft") && entry["disabled"]!=true && entry["target"].is_object()=>{
                let mut target=entry["target"].clone();
                if self.openma.state["workspaces"].as_array().into_iter().flatten().any(|w|w["id"]==target["workspaceId"] && w["provider"]=="cursor-cloud") {target["cursor"]=json!({"sourcePath":self.cwd});}
                self.openma.drafts.insert(self.active.clone(),target);
            }
            _=>{}
        }
        self.popup=None;cx.notify();
    }
}
