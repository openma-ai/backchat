//! Original settings/Agents.tsx setup lifecycle backed by managed native installs and ACP probes.
use super::*;
use crate::terminal::TerminalView;
use backchat_core::installer::{AuthEvent, AuthHandle, AuthLaunch, Inspection, SetupService};
use std::{collections::BTreeMap, sync::mpsc};
enum SetupResult {
    Operation {
        agent: String,
        operation: String,
        result: Result<(), String>,
    },
    Inspection {
        agent: String,
        result: Result<Inspection, String>,
    },
    Auth {
        agent: String,
        result: Result<AuthHandle, String>,
    },
    Registry(Result<(), String>),
}
struct AuthTerminal {
    agent: String,
    view: Entity<TerminalView>,
    waits: Vec<Value>,
    finished: bool,
}
pub(super) struct AgentSetup {
    initialized: bool,
    tx: mpsc::Sender<SetupResult>,
    rx: mpsc::Receiver<SetupResult>,
    busy: HashMap<String, String>,
    pub(super) inspections: HashMap<String, Inspection>,
    errors: HashMap<String, String>,
    search: Entity<TextInput>,
    selected: Option<String>,
    methods: HashMap<String, String>,
    credentials: HashMap<String, Entity<TextInput>>,
    auth: HashMap<String, AuthHandle>,
    terminals: HashMap<String, AuthTerminal>,
    custom: bool,
    custom_id: Entity<TextInput>,
    custom_label: Entity<TextInput>,
    custom_command: Entity<TextInput>,
    custom_args: Entity<TextInput>,
    custom_env: Entity<TextInput>,
}
impl AgentSetup {
    pub fn new(cx: &mut Context<Backchat>) -> Self {
        let (tx, rx) = mpsc::channel();
        let search = cx.new(|cx| TextInput::new("Search agents…", false, cx));
        let custom_id = cx.new(|cx| TextInput::new("studio", false, cx));
        let custom_label = cx.new(|cx| TextInput::new("Studio ACP", false, cx));
        let custom_command = cx.new(|cx| TextInput::new("/usr/local/bin/studio-acp", false, cx));
        let custom_args = cx.new(|cx| TextInput::new("--acp\n--profile=work", true, cx));
        let custom_env = cx.new(|cx| TextInput::new("STUDIO_TOKEN=…\nOPENAI_API_KEY=…", true, cx));
        for input in [&custom_args, &custom_env] {
            input.update(cx, |i, _| i.enter_inserts_newline = true);
        }
        for input in [
            &search,
            &custom_id,
            &custom_label,
            &custom_command,
            &custom_args,
            &custom_env,
        ] {
            cx.subscribe(input, |_, _, _, cx| cx.notify()).detach();
        }
        Self {
            initialized: false,
            tx,
            rx,
            busy: HashMap::new(),
            inspections: HashMap::new(),
            errors: HashMap::new(),
            search,
            selected: None,
            methods: HashMap::new(),
            credentials: HashMap::new(),
            auth: HashMap::new(),
            terminals: HashMap::new(),
            custom: false,
            custom_id,
            custom_label,
            custom_command,
            custom_args,
            custom_env,
        }
    }
    pub fn apply_theme(&self, t: Theme, cx: &mut Context<Backchat>) {
        for input in [
            &self.search,
            &self.custom_id,
            &self.custom_label,
            &self.custom_command,
            &self.custom_args,
            &self.custom_env,
        ]
        .into_iter()
        .chain(self.credentials.values())
        {
            input.update(cx, |i, cx| {
                i.foreground = t.fg;
                i.hint = t.subtle;
                i.font_size = 12.;
                cx.notify()
            })
        }
    }
}
impl Backchat {
    pub(super) fn load_agent_cache(&mut self) {
        let service = SetupService::new(self.root.clone());
        for agent in &self.agents {
            if let Some(inspection) = service.cached_inspection(agent, &self.cwd) {
                self.agent_setup
                    .inspections
                    .insert(agent.id.clone(), inspection);
            }
        }
    }
    pub(super) fn ensure_agent_setup(&mut self, cx: &mut Context<Self>) {
        if self.page == Page::Settings("agents".into()) && !self.agent_setup.initialized {
            self.agent_setup.initialized = true;
            self.refresh_agent_setup(false, cx);
        }
    }
    fn set_agent_enabled(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) {
        let mut agents = self.config["agents"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mut existing = agents
            .iter()
            .find(|v| v["id"] == id)
            .cloned()
            .unwrap_or(json!({"id":id,"env":[]}));
        agents.retain(|a| a["id"] != id);
        existing["enabled"] = json!(enabled);
        if enabled
            || existing.get("command_override").is_some()
            || existing.get("args_override").is_some()
            || existing.get("label_override").is_some()
            || existing["env"].as_array().is_some_and(|a| !a.is_empty())
        {
            agents.push(existing);
        }
        self.patch(json!({"agents":agents}), cx);
        if enabled && self.selected_agent.is_empty() {
            self.selected_agent = id.into();
        }
    }
    fn agent_operation(&mut self, id: String, operation: &'static str, cx: &mut Context<Self>) {
        if self.agent_setup.busy.contains_key(&id) {
            return;
        }
        let root = self.root.clone();
        let tx = self.agent_setup.tx.clone();
        let agent = self.agents.iter().find(|a| a.id == id).cloned();
        let cwd = self.cwd.clone();
        self.agent_setup.busy.insert(id.clone(), operation.into());
        self.agent_setup.errors.remove(&id);
        std::thread::spawn(move || {
            let service = SetupService::new(root);
            let result = (|| -> anyhow::Result<()> {
                match operation {
                    "install" => {
                        service.install(&id)?;
                    }
                    "upgrade" => {
                        service.upgrade(&id)?;
                    }
                    "uninstall" => {
                        service.uninstall(&id)?;
                    }
                    "logout" => {
                        service.logout(
                            &agent
                                .ok_or_else(|| anyhow::anyhow!("Agent is no longer available"))?,
                            &cwd,
                        )?;
                    }
                    _ => {}
                }
                Ok(())
            })()
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(SetupResult::Operation {
                agent: id,
                operation: operation.into(),
                result,
            });
        });
        cx.notify();
    }
    pub(super) fn inspect_agent(&mut self, id: String, cx: &mut Context<Self>) {
        if self.agent_setup.busy.contains_key(&id) {
            return;
        }
        let Some(agent) = self
            .agents
            .iter()
            .find(|a| a.id == id && a.installed)
            .cloned()
        else {
            return;
        };
        let root = self.root.clone();
        let cwd = self.cwd.clone();
        let tx = self.agent_setup.tx.clone();
        self.agent_setup.busy.insert(id.clone(), "inspect".into());
        std::thread::spawn(move || {
            let result = SetupService::new(root)
                .inspect(&agent, &cwd)
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(SetupResult::Inspection { agent: id, result });
        });
        cx.notify();
    }
    fn refresh_agent_setup(&mut self, registry: bool, cx: &mut Context<Self>) {
        self.agents = discover_agents(&self.root, &self.config);
        for id in self
            .agents
            .iter()
            .filter(|a| a.installed)
            .map(|a| a.id.clone())
            .collect::<Vec<_>>()
        {
            self.inspect_agent(id, cx);
        }
        if registry && !self.agent_setup.busy.contains_key("registry") {
            let root = self.root.clone();
            let tx = self.agent_setup.tx.clone();
            self.agent_setup
                .busy
                .insert("registry".into(), "refresh".into());
            std::thread::spawn(move || {
                let result = backchat_core::agents::refresh_registry(&root)
                    .map(|_| ())
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(SetupResult::Registry(result));
            });
        }
        cx.notify();
    }
    pub(super) fn poll_agent_setup(&mut self, cx: &mut Context<Self>) {
        let responses = self.agent_setup.rx.try_iter().collect::<Vec<_>>();
        for result in responses {
            match result {
                SetupResult::Operation {
                    agent,
                    operation,
                    result,
                } => {
                    self.agent_setup.busy.remove(&agent);
                    match result {
                        Ok(()) => {
                            self.agents = discover_agents(&self.root, &self.config);
                            if operation == "install" {
                                self.set_agent_enabled(&agent, true, cx)
                            }
                            if operation != "uninstall" {
                                self.inspect_agent(agent, cx)
                            }
                        }
                        Err(e) => {
                            self.agent_setup.errors.insert(agent, e);
                        }
                    }
                }
                SetupResult::Inspection { agent, result } => {
                    self.agent_setup.busy.remove(&agent);
                    match result {
                        Ok(inspection) => {
                            if let Some(error) = &inspection.error {
                                self.agent_setup.errors.insert(agent.clone(), error.clone());
                            } else {
                                self.agent_setup.errors.remove(&agent);
                            }
                            self.agent_setup
                                .inspections
                                .insert(agent.clone(), inspection);
                            if self.agent_setup.selected.as_deref() == Some(&agent) {
                                self.prepare_auth_fields(&agent, cx);
                            }
                        }
                        Err(e) => {
                            self.agent_setup.errors.insert(agent, e);
                        }
                    }
                }
                SetupResult::Auth { agent, result } => match result {
                    Ok(handle) => {
                        self.agent_setup.auth.insert(agent, handle);
                    }
                    Err(e) => {
                        self.agent_setup.busy.remove(&agent);
                        self.agent_setup.errors.insert(agent, e);
                    }
                },
                SetupResult::Registry(result) => {
                    self.agent_setup.busy.remove("registry");
                    match result {
                        Ok(()) => self.agents = discover_agents(&self.root, &self.config),
                        Err(e) => {
                            self.notice = Some(format!("Registry could not be refreshed: {e}"))
                        }
                    }
                }
            }
            cx.notify();
        }
        let mut events = vec![];
        for (agent, handle) in &self.agent_setup.auth {
            while let Ok(event) = handle.try_recv() {
                events.push((agent.clone(), event));
            }
        }
        for (agent, event) in events {
            match event {
                AuthEvent::Terminal { request_id, launch } => {
                    self.auth_terminal(&agent, request_id, launch, cx)
                }
                AuthEvent::Request {
                    request_id,
                    method,
                    params,
                } => self.auth_request(&agent, request_id, &method, &params, cx),
                AuthEvent::Environment { values } => {
                    let mut agents = self.config["agents"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    let mut row = agents
                        .iter()
                        .find(|a| a["id"] == agent)
                        .cloned()
                        .unwrap_or(json!({"id":agent,"env":[]}));
                    let mut env = row["env"].as_array().cloned().unwrap_or_default();
                    env.retain(|e| !values.contains_key(e["name"].as_str().unwrap_or("")));
                    env.extend(
                        values
                            .into_iter()
                            .filter(|(_, v)| !v.is_empty())
                            .map(|(name, value)| json!({"name":name,"value":value})),
                    );
                    row["env"] = json!(env);
                    agents.retain(|a| a["id"] != agent);
                    agents.push(row);
                    self.patch(json!({"agents":agents}), cx);
                }
                AuthEvent::Completed { .. } => {
                    self.agent_setup.auth.remove(&agent);
                    self.agent_setup.busy.remove(&agent);
                    self.agent_setup
                        .credentials
                        .retain(|key, _| !key.starts_with(&format!("{agent}/")));
                    self.inspect_agent(agent, cx);
                }
                AuthEvent::Error { error } => {
                    self.agent_setup.auth.remove(&agent);
                    self.agent_setup.busy.remove(&agent);
                    self.agent_setup.errors.insert(
                        agent,
                        error["message"]
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| error.to_string()),
                    );
                }
                AuthEvent::Stderr { .. } => {}
            }
            cx.notify();
        }
        let mut completed = vec![];
        for (id, terminal) in &mut self.agent_setup.terminals {
            if !terminal.finished && !terminal.view.read(cx).is_alive() {
                terminal.finished = true;
                completed.push((
                    id.clone(),
                    terminal.agent.clone(),
                    std::mem::take(&mut terminal.waits),
                ));
            }
        }
        for (id, agent, waits) in completed {
            if let Some(terminal) = self.agent_setup.terminals.get(&id) {
                let result = terminal.view.read(cx).output_snapshot();
                if let Some(handle) = self.agent_setup.auth.get(&agent) {
                    for request in waits {
                        let _ = handle.reply(request, Ok(result["exitStatus"].clone()));
                    }
                }
            }
            self.agent_setup.busy.remove(&agent);
            self.inspect_agent(agent, cx);
            cx.notify();
        }
    }
    fn open_agent_auth(&mut self, id: String, cx: &mut Context<Self>) {
        self.agent_setup.selected = Some(id.clone());
        self.prepare_auth_fields(&id, cx);
        self.inspect_agent(id, cx);
        cx.notify();
    }
    fn prepare_auth_fields(&mut self, id: &str, cx: &mut Context<Self>) {
        let methods = self
            .agent_setup
            .inspections
            .get(id)
            .and_then(|i| i.auth["methods"].as_array())
            .cloned()
            .unwrap_or_default();
        if !self.agent_setup.methods.contains_key(id) {
            if let Some(method) = methods
                .iter()
                .min_by_key(|m| auth_method_order(m))
                .and_then(|m| m["id"].as_str())
            {
                self.agent_setup.methods.insert(id.into(), method.into());
            }
        }
        for method in methods {
            let mid = method["id"].as_str().unwrap_or("");
            for variable in method["vars"].as_array().into_iter().flatten() {
                let name = variable["name"].as_str().unwrap_or("");
                let key = format!("{id}/{mid}/{name}");
                if self.agent_setup.credentials.contains_key(&key) {
                    continue;
                }
                let default = if method["type"] == "env_var" {
                    self.config["agents"]
                        .as_array()
                        .and_then(|a| a.iter().find(|a| a["id"] == id))
                        .and_then(|a| a["env"].as_array())
                        .and_then(|env| env.iter().find(|e| e["name"] == name))
                        .and_then(|v| v["value"].as_str())
                        .map(str::to_owned)
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                let secret = variable["secret"].as_bool().unwrap_or(false);
                let theme = self.theme;
                let input = cx.new(|cx| {
                    let mut i = TextInput::new(name.to_string(), false, cx);
                    i.foreground = theme.fg;
                    i.hint = theme.subtle;
                    i.font_size = 12.;
                    i.masked = secret;
                    i.set_text(default, cx);
                    i
                });
                cx.subscribe(&input, |_, _, _, cx| cx.notify()).detach();
                self.agent_setup.credentials.insert(key, input);
            }
        }
    }
    fn authenticate_agent(&mut self, id: String, cx: &mut Context<Self>) {
        if self.agent_setup.busy.contains_key(&id) {
            return;
        }
        let Some(agent) = self.agents.iter().find(|a| a.id == id).cloned() else {
            return;
        };
        let method = self.agent_setup.methods.get(&id).cloned();
        let prefix = format!("{id}/{}/", method.as_deref().unwrap_or(""));
        let values = self
            .agent_setup
            .credentials
            .iter()
            .filter_map(|(key, input)| {
                key.strip_prefix(&prefix)
                    .map(|name| (name.to_string(), input.read(cx).text()))
            })
            .collect::<BTreeMap<_, _>>();
        let root = self.root.clone();
        let cwd = self.cwd.clone();
        let tx = self.agent_setup.tx.clone();
        self.agent_setup.busy.insert(id.clone(), "auth".into());
        self.agent_setup.errors.remove(&id);
        std::thread::spawn(move || {
            let result = SetupService::new(root)
                .authenticate(&agent, &cwd, method.as_deref(), values)
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(SetupResult::Auth { agent: id, result });
        });
        cx.notify();
    }
    fn auth_terminal(
        &mut self,
        agent: &str,
        request_id: Option<Value>,
        launch: AuthLaunch,
        cx: &mut Context<Self>,
    ) {
        match backchat_core::terminal::Terminal::spawn_command_with_env(
            &launch.command,
            &launch.args,
            &launch
                .env
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            &launch.cwd,
            80,
            14,
        ) {
            Ok(terminal) => {
                let id = terminal.id.clone();
                let theme = self.theme;
                let view = cx.new(|cx| TerminalView::from_terminal(terminal, theme, cx));
                self.agent_setup.terminals.insert(
                    id.clone(),
                    AuthTerminal {
                        agent: agent.into(),
                        view,
                        waits: vec![],
                        finished: false,
                    },
                );
                if let Some(request_id) = request_id {
                    if let Some(handle) = self.agent_setup.auth.get(agent) {
                        let _ = handle.reply(request_id, Ok(json!({"terminalId":id})));
                    }
                }
            }
            Err(e) => {
                self.agent_setup.errors.insert(
                    agent.into(),
                    format!("Could not launch sign-in terminal: {e:#}"),
                );
                if let Some(request_id) = request_id {
                    if let Some(handle) = self.agent_setup.auth.get(agent) {
                        let _ = handle.reply(
                            request_id,
                            Err(json!({"code":-32603,"message":e.to_string()})),
                        );
                    }
                }
            }
        }
        cx.notify();
    }
    fn auth_request(
        &mut self,
        agent: &str,
        id: Value,
        method: &str,
        params: &Value,
        cx: &mut Context<Self>,
    ) {
        let terminal_id = params["terminalId"].as_str().unwrap_or("");
        let result = if let Some(terminal) = self.agent_setup.terminals.get_mut(terminal_id) {
            match method {
                "terminal/output" => Some(Ok(terminal.view.read(cx).output_snapshot())),
                "terminal/wait_for_exit" => {
                    if terminal.view.read(cx).is_alive() {
                        terminal.waits.push(id.clone());
                        None
                    } else {
                        Some(Ok(
                            terminal.view.read(cx).output_snapshot()["exitStatus"].clone()
                        ))
                    }
                }
                "terminal/kill" | "terminal/release" => {
                    let _ = terminal.view.update(cx, |v, cx| v.cancel(cx));
                    Some(Ok(json!({})))
                }
                _ => Some(Err(
                    json!({"code":-32601,"message":format!("Unsupported authentication callback: {method}")}),
                )),
            }
        } else {
            Some(Err(
                json!({"code":-32602,"message":"Unknown authentication terminal"}),
            ))
        };
        if let Some(result) = result {
            if let Some(handle) = self.agent_setup.auth.get(agent) {
                let _ = handle.reply(id, result);
            }
        }
    }
    fn edit_custom_agent(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let row = id
            .as_ref()
            .and_then(|id| {
                self.config["agents"]
                    .as_array()
                    .and_then(|a| a.iter().find(|a| a["id"] == *id))
            })
            .cloned()
            .unwrap_or(Value::Null);
        let fields = [
            (
                &self.agent_setup.custom_id,
                row["id"].as_str().unwrap_or("").to_string(),
            ),
            (
                &self.agent_setup.custom_label,
                row["label_override"].as_str().unwrap_or("").to_string(),
            ),
            (
                &self.agent_setup.custom_command,
                row["command_override"].as_str().unwrap_or("").to_string(),
            ),
            (
                &self.agent_setup.custom_args,
                row["args_override"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_else(|| "--acp".into()),
            ),
            (
                &self.agent_setup.custom_env,
                row["env"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|e| {
                                format!(
                                    "{}={}",
                                    e["name"].as_str().unwrap_or(""),
                                    e["value"].as_str().unwrap_or("")
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default(),
            ),
        ];
        for (input, value) in fields {
            input.update(cx, |i, cx| i.set_text(value, cx));
        }
        self.agent_setup.custom = true;
        cx.notify();
    }
    fn save_custom_agent(&mut self, cx: &mut Context<Self>) {
        let id = self
            .agent_setup
            .custom_id
            .read(cx)
            .text()
            .trim()
            .to_string();
        let command = self
            .agent_setup
            .custom_command
            .read(cx)
            .text()
            .trim()
            .to_string();
        if id.is_empty() || command.is_empty() {
            return;
        }
        let label = self
            .agent_setup
            .custom_label
            .read(cx)
            .text()
            .trim()
            .to_string();
        let args = self
            .agent_setup
            .custom_args
            .read(cx)
            .text()
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let env = parse_env(&self.agent_setup.custom_env.read(cx).text());
        let mut row = json!({"id":id,"enabled":true,"command_override":command,"env":env});
        if !label.is_empty() {
            row["label_override"] = json!(label)
        }
        if !args.is_empty() {
            row["args_override"] = json!(args)
        }
        let mut agents = self.config["agents"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        agents.retain(|a| a["id"] != id);
        agents.push(row);
        self.patch(json!({"agents":agents}), cx);
        self.agent_setup.custom = false;
        self.inspect_agent(id, cx);
    }
    pub(super) fn render_agent_setup(&self, cx: &Context<Self>) -> Div {
        let s = &self.agent_setup;
        let query = s.search.read(cx).text().trim().to_lowercase();
        let filter = |a: &&AgentInfo| {
            query.is_empty()
                || format!("{} {} {}", a.id, a.label, a.command)
                    .to_lowercase()
                    .contains(&query)
        };
        let mut content = div()
            .w_full()
            .max_w(px(920.))
            .mx_auto()
            .p_6()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.tr("Agents", "智能体")),
                    )
                    .child(
                        self.button(
                            "agents-check",
                            if s.busy.values().any(|v| v == "inspect") {
                                "Checking…"
                            } else {
                                "Check again"
                            },
                        )
                        .on_click(cx.listener(|s, _, _, cx| s.refresh_agent_setup(false, cx))),
                    ),
            )
            .child(
                div()
                    .max_w(px(384.))
                    .rounded_lg()
                    .border_1()
                    .border_color(self.theme.border)
                    .px_3()
                    .child(s.search.clone()),
            );
        for (title, installed) in [("Available agents", true), ("Registry", false)] {
            let mut agents = self
                .agents
                .iter()
                .filter(|a| a.installed == installed && !a.custom)
                .filter(filter)
                .collect::<Vec<_>>();
            agents.sort_by_key(|a| if a.id == "dsh-acp" { 0 } else { 1 });
            let mut section =
                div().child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .mb_3()
                        .child(
                            div()
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(self.theme.subtle)
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(self.theme.subtle)
                                        .child(format!(
                                            "{} {}",
                                            agents.len(),
                                            if installed {
                                                "available"
                                            } else {
                                                "installable ACP agents"
                                            }
                                        )),
                                ),
                        )
                        .when(!installed, |d| {
                            d.child(self.button("agents-registry-refresh", "Refresh").on_click(
                                cx.listener(|s, _, _, cx| s.refresh_agent_setup(true, cx)),
                            ))
                        }),
                );
            if agents.is_empty() {
                section = section.child(
                    div()
                        .p_4()
                        .rounded_lg()
                        .border_1()
                        .border_color(self.theme.border)
                        .bg(self.theme.panel)
                        .text_size(px(12.))
                        .child(if installed {
                            "No agent available"
                        } else {
                            "No agents match"
                        })
                        .child(
                            div()
                                .mt_1()
                                .text_size(px(11.))
                                .text_color(self.theme.muted)
                                .child(if query.is_empty() {
                                    "Install and enable an ACP agent from Registry first."
                                } else {
                                    "Try another search."
                                }),
                        ),
                );
            }
            let mut list = div()
                .rounded_xl()
                .border_1()
                .border_color(self.theme.border)
                .overflow_hidden()
                .bg(self.theme.panel);
            for a in agents {
                list = list.child(self.agent_setup_row(a, cx));
            }
            content = content.child(section.child(list));
        }
        let mut custom = div().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(self.section("Custom agent servers"))
                .child(
                    self.button("agents-custom-add", "Add custom agent server")
                        .on_click(cx.listener(|s, _, _, cx| s.edit_custom_agent(None, cx))),
                ),
        );
        for a in self.agents.iter().filter(|a| a.custom).filter(filter) {
            custom = custom.child(self.agent_setup_row(a, cx));
        }
        if s.custom {
            custom = custom.child(self.custom_agent_form(cx));
        }
        content = content.child(custom);
        let enabled = self.config["default"]["prompt_queue_enabled"]
            .as_bool()
            .unwrap_or(true);
        content=content.child(div().child(self.section("Prompt queue")).child(div().p_4().rounded_lg().bg(self.theme.panel).flex().items_center().gap_4().child(div().flex_1().text_size(px(12.)).child("Prompt queue").child(div().mt_1().text_size(px(11.)).text_color(self.theme.muted).child("When enabled, follow-up prompts wait for the current turn to finish. Turning this off sends them immediately only for ACP agents that support Steering; other agents still use a visible queue."))).child(self.button("queue-preference",if enabled{"☑"}else{"☐"}).on_click(cx.listener(move|s,_,_,cx|s.setting("default","prompt_queue_enabled",json!(!enabled),cx))))));
        if let Some(id) = &s.selected {
            if let Some(agent) = self.agents.iter().find(|a| &a.id == id) {
                content = content.child(self.agent_auth_panel(agent, cx));
            }
        }
        div().flex_1().min_w_0().h_full().pt_6().child(
            div()
                .id("agents-scroll")
                .size_full()
                .overflow_y_scroll()
                .child(content),
        )
    }
    fn agent_setup_row(&self, a: &AgentInfo, cx: &Context<Self>) -> Div {
        let id = a.id.clone();
        let inspection = self.agent_setup.inspections.get(&id);
        let status = inspection
            .map(|i| i.auth["status"].as_str().unwrap_or(&i.status))
            .unwrap_or(if a.installed {
                "Not checked"
            } else {
                "Not installed"
            });
        let pending = self.agent_setup.busy.get(&id).cloned();
        let enable = id.clone();
        let enabled = a.enabled;
        let mut controls = div().flex().flex_wrap().items_center().gap_1();
        controls = controls.child(
            self.button(
                format!("agent-enable-{id}"),
                format!("{} Enable", if enabled { "☑" } else { "☐" }),
            )
            .when(!a.installed, |d| d.opacity(0.4))
            .on_click(cx.listener(move |s, _, _, cx| {
                if s.agents.iter().any(|a| a.id == enable && a.installed) {
                    s.set_agent_enabled(&enable, !enabled, cx)
                }
            })),
        );
        if let Some(url) = &a.homepage {
            let url = url.clone();
            controls = controls.child(
                self.button(format!("agent-home-{id}"), "homepage")
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            );
        }
        if !a.installed {
            let install = id.clone();
            controls =
                controls.child(
                    self.button(
                        format!("agent-install-{id}"),
                        if pending.as_deref() == Some("install") {
                            "Installing…"
                        } else {
                            "Install"
                        },
                    )
                    .bg(self.theme.bg)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.agent_operation(install.clone(), "install", cx)
                    })),
                );
        } else {
            let auth = id.clone();
            let upgrade = id.clone();
            let remove = id.clone();
            controls = controls.child(
                self.button(
                    format!("agent-auth-{id}"),
                    if status == "configured" {
                        "Switch account"
                    } else {
                        "Sign in"
                    },
                )
                .bg(self.theme.bg)
                .on_click(cx.listener(move |s, _, _, cx| s.open_agent_auth(auth.clone(), cx))),
            );
            if !a.custom {
                controls = controls
                    .child(
                        self.button(format!("agent-upgrade-{id}"), "Upgrade")
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.agent_operation(upgrade.clone(), "upgrade", cx)
                            })),
                    )
                    .child(
                        self.button(format!("agent-uninstall-{id}"), "")
                            .child(icon("trash.svg", 14.).text_color(self.theme.subtle))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.agent_operation(remove.clone(), "uninstall", cx)
                            })),
                    );
            }
        }
        if a.custom {
            let edit = id.clone();
            let remove = id.clone();
            controls = controls
                .child(self.button(format!("agent-edit-{id}"), "Edit").on_click(
                    cx.listener(move |s, _, _, cx| s.edit_custom_agent(Some(edit.clone()), cx)),
                ))
                .child(
                    self.button(format!("agent-remove-{id}"), "Remove")
                        .on_click(cx.listener(move |s, _, _, cx| {
                            let mut agents =
                                s.config["agents"].as_array().cloned().unwrap_or_default();
                            agents.retain(|a| {
                                a["id"] != remove
                                    || a["command_override"].as_str().is_none_or(str::is_empty)
                            });
                            s.patch(json!({"agents":agents}), cx)
                        })),
                );
        }
        let mut row = div()
            .p_4()
            .border_b_1()
            .border_color(self.theme.border)
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(icon("participants.svg", 18.).text_color(self.theme.subtle))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(a.label.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(self.theme.subtle)
                                    .font_family("Menlo")
                                    .child(id.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(self.theme.subtle)
                                    .child(format!(
                                        "{status}{} · {}",
                                        pending.map(|p| format!(" · {p}…")).unwrap_or_default(),
                                        a.command
                                    )),
                            ),
                    )
                    .child(controls),
            );
        if let Some(error) = self.agent_setup.errors.get(&id) {
            row = row.child(
                div()
                    .text_size(px(11.))
                    .text_color(self.theme.danger)
                    .child(error.clone()),
            );
        }
        row
    }
    fn agent_auth_panel(&self, agent: &AgentInfo, cx: &Context<Self>) -> Div {
        let s = &self.agent_setup;
        let id = agent.id.clone();
        let methods = s
            .inspections
            .get(&id)
            .and_then(|i| i.auth["methods"].as_array())
            .cloned()
            .unwrap_or_default();
        let selected = s.methods.get(&id).map(String::as_str).unwrap_or("");
        let method = methods.iter().find(|m| m["id"] == selected);
        let busy = s.busy.contains_key(&id);
        let mut panel = div()
            .p_5()
            .rounded_xl()
            .border_1()
            .border_color(self.theme.border)
            .bg(self.theme.panel)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(format!("{} · Sign in", agent.label))
                    .child(
                        self.button("auth-close", "×")
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.agent_setup.selected = None;
                                cx.notify()
                            })),
                    ),
            );
        let mut choices = div().flex().flex_wrap().gap_2().my_3();
        for (i, method) in methods.iter().enumerate() {
            let agent = id.clone();
            let mid = method["id"].as_str().unwrap_or("").to_string();
            choices = choices.child(
                self.button(
                    format!("auth-method-{i}"),
                    method["name"].as_str().unwrap_or(&mid).to_string(),
                )
                .when(selected == mid, |d| d.bg(self.theme.bubble))
                .on_click(cx.listener(move |s, _, _, cx| {
                    if let Some(previous) = s.agent_setup.methods.insert(agent.clone(), mid.clone())
                    {
                        let prefix = format!("{agent}/{previous}/");
                        s.agent_setup
                            .credentials
                            .retain(|key, _| !key.starts_with(&prefix));
                    }
                    s.prepare_auth_fields(&agent, cx);
                    cx.notify()
                })),
            );
        }
        panel = panel.child(choices);
        if let Some(method) = method {
            if let Some(description) = method["description"].as_str() {
                panel = panel.child(
                    div()
                        .my_2()
                        .text_size(px(12.))
                        .text_color(self.theme.muted)
                        .child(description.to_string()),
                );
            }
            for variable in method["vars"].as_array().into_iter().flatten() {
                let name = variable["name"].as_str().unwrap_or("");
                if let Some(input) = s.credentials.get(&format!("{id}/{selected}/{name}")) {
                    panel = panel.child(
                        self.agent_field(variable["label"].as_str().unwrap_or(name), input.clone()),
                    );
                }
            }
        }
        for (terminal_id, terminal) in &s.terminals {
            if terminal.agent == id {
                panel = panel.child(
                    div()
                        .id(ElementId::Name(
                            format!("auth-terminal-{terminal_id}").into(),
                        ))
                        .h(px(240.))
                        .my_3()
                        .child(terminal.view.clone()),
                );
            }
        }
        if let Some(error) = s.errors.get(&id) {
            panel = panel.child(
                div()
                    .my_2()
                    .text_color(self.theme.danger)
                    .text_size(px(12.))
                    .child(error.clone()),
            );
        }
        let auth = id.clone();
        let inspect = id.clone();
        let logout = id.clone();
        let cancel = id.clone();
        let primary = if busy {
            "Opening…"
        } else if method.is_some_and(|m| m["type"] == "env_var" || m["form"] == "fields") {
            "Save and continue"
        } else if method.is_some_and(|m| m["type"] == "terminal") {
            "Open terminal"
        } else {
            "Sign in"
        };
        panel.child(
            div()
                .mt_4()
                .flex()
                .justify_end()
                .gap_2()
                .when(
                    s.inspections
                        .get(&id)
                        .is_some_and(|i| i.auth["supportsLogout"] == true),
                    |d| {
                        d.child(self.button("auth-logout", "Sign out").on_click(cx.listener(
                            move |s, _, _, cx| s.agent_operation(logout.clone(), "logout", cx),
                        )))
                    },
                )
                .child(
                    self.button("auth-check", "Check again").on_click(
                        cx.listener(move |s, _, _, cx| s.inspect_agent(inspect.clone(), cx)),
                    ),
                )
                .when(busy, |d| {
                    d.child(self.button("auth-cancel", "Cancel").on_click(cx.listener(
                        move |s, _, _, cx| {
                            if let Some(handle) = s.agent_setup.auth.remove(&cancel) {
                                handle.cancel();
                            }
                            s.agent_setup.busy.remove(&cancel);
                            cx.notify()
                        },
                    )))
                })
                .child(
                    self.button("auth-start", primary)
                        .bg(self.theme.fg)
                        .text_color(self.theme.bg)
                        .when(busy, |d| d.opacity(0.4))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if !busy {
                                s.authenticate_agent(auth.clone(), cx)
                            }
                        })),
                ),
        )
    }
    fn agent_field(&self, label: &str, input: Entity<TextInput>) -> Div {
        div()
            .my_2()
            .child(
                div()
                    .mb_1()
                    .text_size(px(11.))
                    .text_color(self.theme.muted)
                    .child(label.to_string()),
            )
            .child(
                div()
                    .px_3()
                    .py_1()
                    .rounded_lg()
                    .border_1()
                    .border_color(self.theme.border)
                    .bg(self.theme.bg)
                    .child(input),
            )
    }
    fn custom_agent_form(&self, cx: &Context<Self>) -> Div {
        let s = &self.agent_setup;
        div()
            .p_4()
            .rounded_xl()
            .bg(self.theme.panel)
            .child(self.agent_field("ID", s.custom_id.clone()))
            .child(self.agent_field("Label", s.custom_label.clone()))
            .child(self.agent_field("Command", s.custom_command.clone()))
            .child(self.agent_field("Arguments · one per line", s.custom_args.clone()))
            .child(self.agent_field("Environment · NAME=value", s.custom_env.clone()))
            .child(
                div()
                    .mt_3()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(self.button("custom-cancel", "Cancel").on_click(cx.listener(
                        |s, _, _, cx| {
                            s.agent_setup.custom = false;
                            cx.notify()
                        },
                    )))
                    .child(
                        self.button("custom-save", "Save")
                            .on_click(cx.listener(|s, _, _, cx| s.save_custom_agent(cx))),
                    ),
            )
    }
}
fn parse_env(text: &str) -> Vec<Value> {
    text.lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter_map(|line| {
            let (name, value) = line.split_once('=').unwrap_or((line, ""));
            let name = name.trim();
            (!name.is_empty()).then(|| json!({"name":name,"value":value.trim()}))
        })
        .collect()
}

fn auth_method_order(method: &Value) -> usize {
    if method["type"] == "terminal" {
        3
    } else if method["vars"]
        .as_array()
        .is_some_and(|vars| vars.iter().any(|v| v["name"] == "baseUrl"))
    {
        2
    } else if method["type"] == "env_var"
        || method["form"] == "fields"
        || method["vars"].as_array().is_some_and(|v| !v.is_empty())
    {
        1
    } else {
        0
    }
}
