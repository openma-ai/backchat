//! Side ChatView controls use the same normalized ACP configuration and prompt rules.
use super::*;
use crate::composer_logic as logic;
impl Backchat {
    pub(super) fn side_options(&self, id: &str) -> Vec<Value> {
        let mut options = self
            .chats
            .get(id)
            .map(|c| c.config.clone())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| {
                self.side_chats
                    .rows
                    .get(id)
                    .map(|r| r.config.clone())
                    .unwrap_or_default()
            });
        for option in &mut options {
            if let Some(value) = option["id"].as_str().and_then(|key| {
                self.composer_state
                    .overrides
                    .get(id)
                    .and_then(|v| v.get(key))
            }) {
                if !self.chats.get(id).is_some_and(|c| c.ready) {
                    option["currentValue"] = value.clone();
                }
            }
        }
        options
    }
    fn side_set_config(
        &mut self,
        session: &str,
        key: String,
        value: Value,
        cx: &mut Context<Self>,
    ) {
        let legacy = self
            .side_options(session)
            .iter()
            .any(|o| o["id"] == key && o["_nativeLegacyMode"] == true);
        if self.chats.get(session).is_some_and(|c| c.ready) {
            self.command(if legacy {
                Command::SetMode {
                    local_id: session.into(),
                    mode_id: value.as_str().unwrap_or("").into(),
                }
            } else {
                Command::SetConfig {
                    local_id: session.into(),
                    config_id: key,
                    value,
                }
            })
        } else {
            self.composer_state
                .overrides
                .entry(session.into())
                .or_default()
                .insert(key, value);
        }
        self.side_chats.composer_menu = None;
        cx.notify();
    }
    fn toggle_side_menu(&mut self, id: &str, key: &str, cx: &mut Context<Self>) {
        let next = (id.to_owned(), key.to_owned());
        self.side_chats.composer_menu = if self.side_chats.composer_menu.as_ref() == Some(&next) {
            None
        } else {
            Some(next)
        };
        cx.notify();
    }
    pub(super) fn render_side_config_controls(&self, id: &str, cx: &Context<Self>) -> Div {
        let options = self.side_options(id);
        let permission = logic::permission_option(&options);
        let mode = self.config["default"]["permission_mode"]
            .as_str()
            .unwrap_or("ask");
        let label = permission.map(option_label).unwrap_or_else(|| {
            match mode {
                "auto" => self.tr("Full access", "完全访问"),
                "read_only" => self.tr("Read-only", "只读"),
                _ => self.tr("Ask each time", "每次询问"),
            }
            .into()
        });
        let permission_key = permission
            .and_then(|o| o["id"].as_str())
            .unwrap_or("__permission")
            .to_string();
        let sid = id.to_string();
        let mut controls = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .child(
                self.button(format!("side-permission-{id}"), label)
                    .px_1()
                    .text_size(px(11.))
                    .child(icon("chevron-down.svg", 10.))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.toggle_side_menu(&sid, &permission_key, cx)
                    })),
            );
        for option in logic::inline_options(&options) {
            let key = option["id"].as_str().unwrap_or("").to_string();
            let sid = id.to_string();
            controls = controls.child(
                self.button(format!("side-inline-{id}-{key}"), option_label(&option))
                    .px_1()
                    .text_size(px(11.))
                    .on_click(cx.listener(move |s, _, _, cx| s.toggle_side_menu(&sid, &key, cx))),
            );
        }
        let run = logic::run_options(&options);
        let label = run
            .iter()
            .find(|o| o["category"] == "model")
            .map(option_label)
            .unwrap_or_else(|| {
                self.side_chats
                    .rows
                    .get(id)
                    .map(|r| {
                        self.agents
                            .iter()
                            .find(|a| a.id == r.agent)
                            .map(|a| a.label.clone())
                            .unwrap_or_else(|| r.agent.clone())
                    })
                    .unwrap_or_default()
            });
        let sid = id.to_string();
        controls.child(
            self.button(format!("side-run-{id}"), label)
                .px_1()
                .max_w(px(115.))
                .truncate()
                .text_size(px(11.))
                .child(icon("chevron-down.svg", 10.))
                .on_click(cx.listener(move |s, _, _, cx| s.toggle_side_menu(&sid, "__run", cx))),
        )
    }
    pub(super) fn render_side_config_menu(&self, id: &str, cx: &Context<Self>) -> Div {
        let Some((session, key)) = self
            .side_chats
            .composer_menu
            .as_ref()
            .filter(|(s, _)| s == id)
        else {
            return div();
        };
        let options = self.side_options(id);
        let mut menu = div()
            .mx_3()
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(self.theme.border)
            .bg(self.theme.panel)
            .max_h(px(290.));
        if key == "__permission" {
            for (value, label) in [
                ("auto", self.tr("Full access", "完全访问")),
                ("ask", self.tr("Ask each time", "每次询问")),
                ("read_only", self.tr("Read-only", "只读")),
            ] {
                menu = menu.child(
                    self.row(
                        format!("side-permission-{value}"),
                        label,
                        self.config["default"]["permission_mode"] == value,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.side_chats.composer_menu = None;
                        s.setting("default", "permission_mode", json!(value), cx)
                    })),
                );
            }
        } else {
            let chosen = if key == "__run" {
                logic::run_options(&options)
            } else {
                options
                    .iter()
                    .filter(|o| o["id"] == *key)
                    .cloned()
                    .collect()
            };
            for option in chosen {
                let key = option["id"].as_str().unwrap_or("").to_string();
                menu = menu.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_size(px(11.))
                        .text_color(self.theme.subtle)
                        .child(option["name"].as_str().unwrap_or("").to_string()),
                );
                if option["type"] == "boolean" {
                    let session = session.clone();
                    let value = !option["currentValue"].as_bool().unwrap_or(false);
                    menu = menu.child(
                        self.row(
                            format!("side-config-{key}"),
                            if value { "Off" } else { "On" },
                            !value,
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.side_set_config(&session, key.clone(), json!(value), cx)
                        })),
                    );
                } else {
                    for item in logic::flat_values(&option) {
                        let session = session.clone();
                        let key = key.clone();
                        let value = item["value"].clone();
                        let permission =
                            logic::permission_option(&options).is_some_and(|p| p["id"] == key);
                        let mut row = self
                            .row(
                                format!("side-config-{key}-{}", item["value"]),
                                item["name"].as_str().unwrap_or("").to_string(),
                                option["currentValue"] == value,
                            )
                            .h_auto()
                            .flex_col()
                            .items_start();
                        if let Some(hint) = logic::option_hint(&option, &item) {
                            row = row.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(self.theme.muted)
                                    .child(hint),
                            );
                        }
                        menu = menu.child(row.on_click(cx.listener(move |s, _, _, cx| {
                            if permission && s.config["default"]["permission_mode"] != "ask" {
                                s.setting("default", "permission_mode", json!("ask"), cx);
                            }
                            s.side_set_config(&session, key.clone(), value.clone(), cx)
                        })));
                    }
                }
            }
        }
        div().child(
            div()
                .id("side-config-scroll")
                .max_h(px(290.))
                .overflow_y_scroll()
                .child(menu),
        )
    }
    pub(super) fn ensure_side_terminal(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.side_chats.terminals.contains_key(id) {
            return;
        }
        let Some(row) = self.side_chats.rows.get(id).cloned() else {
            return;
        };
        let cwd = row.native["terminalCwd"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                self.parent_profile(&row.parent)
                    .map(|r| PathBuf::from(r.cwd))
            })
            .unwrap_or_else(|| self.cwd.clone());
        let theme = self.theme;
        match backchat_core::terminal::Terminal::spawn(&cwd, 80, 24) {
            Ok(terminal) => {
                let runtime_id = terminal.id.clone();
                let view =
                    cx.new(|cx| crate::terminal::TerminalView::from_terminal(terminal, theme, cx));
                self.side_chats.terminals.insert(id.into(), view);
                if let Some(row) = self.side_chats.rows.get_mut(id) {
                    row.native["payload"] = json!(runtime_id);
                    row.native["terminalCwd"] = json!(cwd);
                    row.native["needsRestore"] = json!(false);
                }
                self.side_chats.terminal_errors.remove(id);
            }
            Err(error) => {
                self.side_chats
                    .terminal_errors
                    .insert(id.into(), format!("Could not start terminal: {error:#}"));
            }
        }
    }
    pub(in crate::app) fn open_side_terminal(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let cwd = self.cwd.clone();
        let label = cwd
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let id = self.open_side_tool("terminal", json!({"terminalCwd":cwd}), label, cx);
        if let Some(terminal) = self.side_chats.terminals.get(&id) {
            w.focus(&terminal.read(cx).focus);
        }
        self.save_side_chats();
    }
}
fn option_label(option: &Value) -> String {
    logic::flat_values(option)
        .iter()
        .find(|v| v["value"] == option["currentValue"])
        .and_then(|v| v["name"].as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            option["currentValue"]
                .as_str()
                .unwrap_or(option["name"].as_str().unwrap_or(""))
                .to_string()
        })
}
impl Backchat {
    pub(super) fn side_commands(&self, id: &str) -> Vec<Value> {
        let agent = self
            .side_chats
            .rows
            .get(id)
            .map(|r| r.agent.as_str())
            .unwrap_or("");
        let commands = self
            .chats
            .get(id)
            .map(|c| c.commands.clone())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| {
                self.side_chats
                    .rows
                    .get(id)
                    .map(|r| r.commands.clone())
                    .unwrap_or_default()
            });
        logic::with_host_commands(
            logic::normalize_commands(&json!(commands)),
            &self.side_options(id),
            agent,
            !self.chats.get(id).is_some_and(|c| !c.config.is_empty()),
        )
    }
    pub(super) fn side_visible_slash(&self, id: &str, cx: &App) -> Vec<Value> {
        let text = self
            .side_chats
            .inputs
            .get(id)
            .map(|i| i.read(cx).text())
            .unwrap_or_default();
        if self.side_chats.dismissed.get(id) == Some(&text)
            || self.composer_state.skills.contains_key(id)
            || self.composer_state.armed.contains_key(id)
        {
            return vec![];
        }
        logic::slash_query(&text)
            .map(|q| logic::visible_commands(&self.side_commands(id), q))
            .unwrap_or_default()
    }
    pub(super) fn side_update_keys(&mut self, id: &str, cx: &mut Context<Self>) {
        let commands = self.side_visible_slash(id, cx);
        let hint =
            self.side_chats.inputs.get(id).is_some_and(|i| {
                logic::hint(&i.read(cx).text(), &self.side_commands(id)).is_some()
            });
        if let Some(input) = self.side_chats.inputs.get(id) {
            input.update(cx, |i, _| {
                i.completion_active = !commands.is_empty();
                i.tab_completion = !commands.is_empty() || hint;
            });
        }
    }
    pub(super) fn side_pick_slash(&mut self, id: &str, command: Value, cx: &mut Context<Self>) {
        let agent = self
            .side_chats
            .rows
            .get(id)
            .map(|r| r.agent.clone())
            .unwrap_or_default();
        let mut submit = false;
        let text = if logic::is_skill(&command) {
            self.composer_state.skills.insert(id.into(), command);
            String::new()
        } else if let Some((key, value)) = logic::host_action(&command, &agent) {
            self.side_set_config(id, key, value, cx);
            String::new()
        } else if command.get("input").is_some() {
            self.composer_state.armed.insert(id.into(), command);
            String::new()
        } else {
            submit = true;
            format!("/{}", command["name"].as_str().unwrap_or(""))
        };
        if let Some(input) = self.side_chats.inputs.get(id) {
            input.update(cx, |i, cx| i.set_text(text.clone(), cx));
        }
        self.side_chats.dismissed.insert(id.into(), text);
        self.side_update_keys(id, cx);
        if submit {
            self.send_side(id, false, cx)
        }
        cx.notify();
    }
    pub(super) fn side_input_event(
        &mut self,
        id: &str,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::NavigateEdge(last) => {
                let len = self.side_visible_slash(id, cx).len();
                if len > 0 {
                    self.side_chats.picker_index.insert(id.into(), if *last { len - 1 } else { 0 });
                    cx.notify();
                }
            },
            InputEvent::Submit { queue } => {
                let commands = self.side_visible_slash(id, cx);
                let index = self.side_chats.picker_index.get(id).copied().unwrap_or(0);
                if let Some(command) = commands.get(index.min(commands.len().saturating_sub(1))) {
                    self.side_pick_slash(id, command.clone(), cx)
                } else {
                    self.send_side(id, *queue, cx)
                }
            }
            InputEvent::Changed(text) => {
                self.drafts.insert(id.into(), text.clone());
                self.side_chats.picker_index.insert(id.into(), 0);
                self.save_drafts();
                self.side_update_keys(id, cx);
                cx.notify();
            }
            InputEvent::Navigate(delta) => {
                let len = self.side_visible_slash(id, cx).len();
                if len > 0 {
                    let index = self.side_chats.picker_index.entry(id.into()).or_default();
                    *index = (*index as isize + delta).rem_euclid(len as isize) as usize;
                }
                cx.notify();
            }
            InputEvent::Complete => {
                let commands = self.side_visible_slash(id, cx);
                let index = self.side_chats.picker_index.get(id).copied().unwrap_or(0);
                if let Some(command) = commands.get(index.min(commands.len().saturating_sub(1))) {
                    self.side_pick_slash(id, command.clone(), cx)
                } else if let Some(input) = self.side_chats.inputs.get(id) {
                    let text = input.read(cx).text();
                    if let Some(hint) =
                        logic::hint(&text, &self.side_commands(id)).map(str::to_string)
                    {
                        let prefix = text.trim_end();
                        let start = prefix.len() + 1;
                        input.update(cx, |i, cx| {
                            i.set_text(format!("{prefix} {hint}"), cx);
                            i.select_bytes(start..start + hint.len(), cx);
                        });
                    }
                }
            }
            InputEvent::Escape => {
                self.side_chats.composer_menu = None;
                self.side_chats.dismissed.insert(
                    id.into(),
                    self.side_chats
                        .inputs
                        .get(id)
                        .map(|i| i.read(cx).text())
                        .unwrap_or_default(),
                );
                self.side_update_keys(id, cx);
                cx.notify();
            }
            InputEvent::EmptyBackspace => {
                if self.composer_state.skills.remove(id).is_none()
                    && self.composer_state.armed.remove(id).is_none()
                {
                    if let Some(files) = self.side_chats.attachments.get_mut(id) {
                        files.pop();
                    }
                }
                self.side_update_keys(id, cx);
                cx.notify();
            }
        }
    }
    pub(super) fn render_side_slash(&self, id: &str, cx: &Context<Self>) -> Div {
        let commands = self.side_visible_slash(id, cx);
        if commands.is_empty() {
            return div();
        }
        let index = self.side_chats.picker_index.get(id).copied().unwrap_or(0);
        let mut menu = div()
            .mx_3()
            .p_1()
            .rounded_lg()
            .border_1()
            .border_color(self.theme.border)
            .bg(self.theme.panel);
        for (i, command) in commands.into_iter().enumerate() {
            let sid = id.to_string();
            menu = menu.child(
                self.row(
                    format!("side-slash-{id}-{i}"),
                    format!("/{}", command["name"].as_str().unwrap_or("")),
                    index == i,
                )
                .h_auto()
                .min_h(px(36.))
                .flex_col()
                .items_start()
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(self.theme.muted)
                        .child(command["description"].as_str().unwrap_or("").to_string()),
                )
                .on_click(
                    cx.listener(move |s, _, _, cx| s.side_pick_slash(&sid, command.clone(), cx)),
                ),
            );
        }
        div().child(
            div()
                .id("side-slash-scroll")
                .max_h(px(260.))
                .overflow_y_scroll()
                .child(menu),
        )
    }
}
