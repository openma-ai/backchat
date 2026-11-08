//! Cold-draft configuration, original slash transport, and recent run preferences.
use super::*;
use crate::composer_logic as logic;
#[derive(Default)]
pub(super) struct ComposerState {
    pub overrides: HashMap<String, HashMap<String, Value>>,
    pub recent: Value,
    pub picker_index: usize,
    pub dismissed: Option<String>,
    pub skills: HashMap<String, Value>,
    pub armed: HashMap<String, Value>,
}
impl ComposerState {
    pub fn new(root: &std::path::Path) -> Self {
        Self {
            recent: std::fs::read(root.join("backchat-native-run-preferences.json"))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_else(|| json!({"configByAgent":{}})),
            ..Default::default()
        }
    }
}
impl Backchat {
    pub(super) fn composer_options(&self) -> Vec<Value> {
        let mut options = if let Some(chat) = self
            .chats
            .get(&self.active)
            .filter(|c| c.ready || !c.config.is_empty())
        {
            chat.config.clone()
        } else {
            self.agent_setup
                .inspections
                .get(&self.selected_agent)
                .map(|i| logic::normalize_options(&json!(i.config_options)))
                .unwrap_or_default()
        };
        // I7: once initialized, the agent's confirmed configOptions own currentValue.
        // Draft choices seed initialization only; they cannot mask later ACP responses.
        let ready = self.chats.get(&self.active).is_some_and(|c| c.ready);
        let recent = &self.composer_state.recent["configByAgent"][&self.selected_agent];
        for option in &mut options {
            let Some(id) = option["id"].as_str() else {
                continue;
            };
            let explicit = self
                .composer_state
                .overrides
                .get(&self.active)
                .and_then(|v| v.get(id)).filter(|_| !ready);
            let v = explicit.or_else(|| {
                (!self.chats.get(&self.active).is_some_and(|c| c.ready) && !is_preset(option))
                    .then(|| recent.get(id))
                    .flatten()
            });
            if let Some(v) = v {
                if (option["type"] == "boolean" && v.is_boolean())
                    || (option["type"] == "select"
                        && v.is_string()
                        && (explicit.is_some()
                            || select_values(option).iter().any(|o| o["value"] == *v)))
                {
                    option["currentValue"] = v.clone();
                }
            }
        }
        options
    }
    pub(super) fn composer_commands(&self) -> Vec<Value> {
        let options = self.composer_options();
        let commands = self
            .chats
            .get(&self.active)
            .filter(|c| c.ready || !c.commands.is_empty())
            .map(|c| logic::normalize_commands(&json!(c.commands)))
            .or_else(|| {
                self.agent_setup
                    .inspections
                    .get(&self.selected_agent)
                    .map(|i| logic::normalize_commands(&json!(i.available_commands)))
            })
            .unwrap_or_default();
        logic::with_host_commands(
            commands,
            &options,
            &self.selected_agent,
            !self
                .chats
                .get(&self.active)
                .is_some_and(|c| !c.config.is_empty()),
        )
    }
    pub(super) fn set_composer_config(&mut self, id: String, value: Value, cx: &mut Context<Self>) {
        if self.chats.get(&self.active).is_some_and(|c| c.ready) {
            let legacy = self
                .composer_options()
                .iter()
                .any(|o| o["id"] == id && o["_nativeLegacyMode"] == true);
            if legacy {
                self.command(Command::SetMode {
                    local_id: self.active.clone(),
                    mode_id: value.as_str().unwrap_or("").into(),
                });
            } else {
                self.command(Command::SetConfig {
                    local_id: self.active.clone(),
                    config_id: id,
                    value,
                });
            }
        } else {
            self.composer_state
                .overrides
                .entry(self.active.clone())
                .or_default()
                .insert(id, value);
        }
        cx.notify();
    }
    pub(super) fn remember_composer_run(&mut self) {
        let mut values = serde_json::Map::new();
        for o in self.composer_options() {
            if let Some(id) = o["id"].as_str() {
                values.insert(id.into(), o["currentValue"].clone());
            }
        }
        for (id, value) in self
            .composer_state
            .overrides
            .get(&self.active)
            .into_iter()
            .flatten()
        {
            values.insert(id.clone(), value.clone());
        }
        self.composer_state
            .overrides
            .insert(self.active.clone(), values.clone().into_iter().collect());
        if !self.composer_state.recent.is_object() {
            self.composer_state.recent = json!({"configByAgent":{}});
        }
        if !self.composer_state.recent["configByAgent"].is_object() {
            self.composer_state.recent["configByAgent"] = json!({});
        }
        self.composer_state.recent["agentId"] = json!(self.selected_agent);
        self.composer_state.recent["configByAgent"][&self.selected_agent] = json!(values);
        if let Ok(bytes) = serde_json::to_vec(&self.composer_state.recent) {
            let _ = std::fs::write(
                self.root.join("backchat-native-run-preferences.json"),
                bytes,
            );
        }
    }
    pub(super) fn continue_session_startup(&mut self, id: &str) {
        let Some(chat) = self.chats.get_mut(id) else {
            return;
        };
        if !chat.ready || chat.configuring {
            return;
        }
        if !chat.pending_config.is_empty() {
            let (config_id, value) = chat.pending_config.remove(0);
            let legacy = chat
                .config
                .iter()
                .any(|o| o["id"] == config_id && o["_nativeLegacyMode"] == true);
            chat.configuring = true;
            let command = if legacy {
                Command::SetMode {
                    local_id: id.into(),
                    mode_id: value.as_str().unwrap_or("").into(),
                }
            } else {
                Command::SetConfig {
                    local_id: id.into(),
                    config_id,
                    value,
                }
            };
            self.command(command);
            return;
        }
        let calls = std::mem::take(&mut chat.pending_calls);
        let pending = std::mem::take(&mut chat.queued);
        for (method, params) in calls {
            self.command(Command::Call {
                local_id: id.into(),
                method,
                params,
            });
        }
        for (turn_id, mut prompt) in pending {
            if let Some(chat) = self.chats.get(id).filter(|c| {
                c.initialized
                    .pointer("/agentCapabilities/promptCapabilities/image")
                    == Some(&json!(true))
            }) {
                if let Some(user) = chat
                    .messages
                    .iter()
                    .find(|m| m.kind == "user" && m.key == turn_id)
                {
                    for block in &mut prompt {
                        if block["type"] == "resource_link" {
                            if let Some(a) = user.detail["attachments"]
                                .as_array()
                                .and_then(|a| a.iter().find(|a| a["uri"] == block["uri"]))
                            {
                                if let Some(path) = a["path"].as_str() {
                                    if let Ok(Some(full)) =
                                        backchat_core::local_files::attachment(&PathBuf::from(path))
                                    {
                                        *block = attachment_block(&full, true);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            self.command(Command::Prompt {
                local_id: id.into(),
                turn_id,
                prompt,
            });
        }
    }
    pub(super) fn visible_slash(&self, cx: &App) -> Vec<Value> {
        let text = self.input.read(cx).text();
        if self.composer_state.dismissed.as_deref() == Some(&text)
            || self.composer_state.skills.contains_key(&self.active)
        {
            return vec![];
        }
        logic::slash_query(&text)
            .map(|q| logic::visible_commands(&self.composer_commands(), q))
            .unwrap_or_default()
    }
    pub(super) fn update_composer_keys(&mut self, cx: &mut Context<Self>) {
        let commands = self.visible_slash(cx);
        let hint = logic::hint(&self.input.read(cx).text(), &self.composer_commands()).is_some();
        let mentions = !self.mention_candidates(cx).is_empty();
        self.input.update(cx, |i, _| {
            i.completion_active = !commands.is_empty() || mentions;
            i.tab_completion = !commands.is_empty() || hint || mentions;
        });
    }
    pub(super) fn composer_navigate(&mut self, delta: isize, cx: &mut Context<Self>) {
        let mentions = self.mention_candidates(cx);
        if !mentions.is_empty() {
            self.mentions.index =
                (self.mentions.index as isize + delta).rem_euclid(mentions.len() as isize) as usize;
            cx.notify();
            return;
        }
        let len = self.visible_slash(cx).len();
        if len > 0 {
            self.composer_state.picker_index = (self.composer_state.picker_index as isize + delta)
                .rem_euclid(len as isize) as usize;
        }
        cx.notify();
    }
    pub(super) fn complete_composer(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let mentions = self.mention_candidates(cx);
        if let Some(candidate) =
            mentions.get(self.mentions.index.min(mentions.len().saturating_sub(1)))
        {
            self.pick_mention(candidate.clone(), w, cx);
            return;
        }
        let commands = self.visible_slash(cx);
        if let Some(command) = commands.get(
            self.composer_state
                .picker_index
                .min(commands.len().saturating_sub(1)),
        ) {
            self.pick_slash(command.clone(), w, cx);
            return;
        }
        let text = self.input.read(cx).text();
        if let Some(hint) = logic::hint(&text, &self.composer_commands()).map(str::to_owned) {
            let prefix = text.trim_end_matches([' ', '\t']);
            let start = prefix.len() + 1;
            self.input.update(cx, |i, cx| {
                i.set_text(format!("{prefix} {hint}"), cx);
                i.select_bytes(start..start + hint.len(), cx);
            });
            self.update_composer_keys(cx);
        }
    }
    pub(super) fn intercept_composer_submit(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mentions = self.mention_candidates(cx);
        if let Some(candidate) =
            mentions.get(self.mentions.index.min(mentions.len().saturating_sub(1)))
        {
            self.pick_mention(candidate.clone(), w, cx);
            return true;
        }
        let commands = self.visible_slash(cx);
        if let Some(command) = commands.get(
            self.composer_state
                .picker_index
                .min(commands.len().saturating_sub(1)),
        ) {
            self.pick_slash(command.clone(), w, cx);
            return true;
        }
        let text = self.input.read(cx).text();
        if self.composer_state.skills.contains_key(&self.active)
            || self.composer_state.armed.contains_key(&self.active)
        {
            return false;
        }
        let name = text
            .trim()
            .strip_prefix('/')
            .filter(|s| !s.chars().any(char::is_whitespace));
        if let Some(name) = name {
            let command = self
                .composer_commands()
                .into_iter()
                .find(|c| c["name"] == name)
                .or_else(|| {
                    (self.selected_agent == "codex-acp" && name == "plan").then(logic::host_plan)
                });
            if let Some(command) = command {
                if let Some((id, value)) = logic::host_action(&command, &self.selected_agent) {
                    self.set_composer_config(id, value, cx);
                    self.input.update(cx, |i, cx| i.set_text("", cx));
                    self.update_composer_keys(cx);
                    return true;
                }
                if command.get("input").is_some() {
                    self.composer_state
                        .armed
                        .insert(self.active.clone(), command);
                    self.input.update(cx, |i, cx| i.set_text("", cx));
                    self.update_composer_keys(cx);
                    return true;
                }
            }
        }
        false
    }
    fn pick_slash(&mut self, command: Value, w: &mut Window, cx: &mut Context<Self>) {
        if logic::is_skill(&command) {
            self.composer_state
                .skills
                .insert(self.active.clone(), command);
            self.input.update(cx, |i, cx| i.set_text("", cx));
        } else if let Some((id, value)) = logic::host_action(&command, &self.selected_agent) {
            self.set_composer_config(id, value, cx);
            self.input.update(cx, |i, cx| i.set_text("", cx));
        } else {
            let text = format!(
                "/{}{}",
                command["name"].as_str().unwrap_or(""),
                if command.get("input").is_some() {
                    " "
                } else {
                    ""
                }
            );
            self.input.update(cx, |i, cx| i.set_text(text.clone(), cx));
            self.composer_state.dismissed = Some(text);
            if command.get("input").is_none() {
                self.send(false, w, cx);
            }
        }
        self.update_composer_keys(cx);
        w.focus(&self.input.read(cx).focus);
        cx.notify();
    }
    pub(super) fn composer_submit_text(&self, cx: &App) -> String {
        let text = self.input.read(cx).text();
        if let Some(command) = self
            .composer_state
            .skills
            .get(&self.active)
            .or_else(|| self.composer_state.armed.get(&self.active))
        {
            let name = command["name"].as_str().unwrap_or("");
            return format!(
                "/{name}{}{}",
                if text.trim().is_empty() { "" } else { " " },
                text.trim()
            );
        }
        text.trim().into()
    }
    pub(super) fn composer_empty_backspace(&mut self, cx: &mut Context<Self>) {
        if self.composer_state.skills.remove(&self.active).is_none()
            && self.composer_state.armed.remove(&self.active).is_none()
        {
            self.attachments.pop();
        }
        self.update_composer_keys(cx);
        cx.notify();
    }
    pub(super) fn composer_escape(&mut self, cx: &mut Context<Self>) {
        if self.mcp_apps_escape(cx) {
            return;
        }
        self.mentions.dismissed = Some(self.input.read(cx).text());
        self.composer_state.dismissed = Some(self.input.read(cx).text());
        self.popup = None;
        self.update_composer_keys(cx);
        cx.notify();
    }
    pub(super) fn render_slash_picker(&self, cx: &Context<Self>) -> Div {
        let commands = self.visible_slash(cx);
        let t = self.theme;
        let l = self.layout();
        let mut list = div()
            .mb(px(l.px(8.)))
            .max_h(px(l.px(280.)))
            .rounded(px(l.composer.radius))
            .border_1()
            .border_color(t.surface.raised_border)
            .bg(t.surface.panel)
            .p(px(l.px(4.)))
            .child(
                div()
                    .text_size(px(l.px(11.)))
                    .text_color(t.text.subtle)
                    .px(px(l.px(8.)))
                    .child(self.tr("Commands", "命令")),
            );
        for (index, command) in commands.into_iter().enumerate() {
            let selected = index == self.composer_state.picker_index;
            let name = command["name"].as_str().unwrap_or("").to_owned();
            let description = command["description"].as_str().unwrap_or("").to_owned();
            list = list.child(
                self.row(format!("slash-{index}"), "", selected)
                    .h_auto()
                    .min_h(px(l.px(36.)))
                    .py(px(l.px(4.)))
                    .child(
                        div()
                            .w(px(l.px(150.)))
                            .flex_shrink_0()
                            .truncate()
                            .child(format!("/{name}")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(l.type_scale.caption))
                            .text_color(t.text.muted)
                            .child(description),
                    )
                    .on_click(cx.listener(move |s, _, w, cx| s.pick_slash(command.clone(), w, cx))),
            );
        }
        div().child(
            div()
                .id("slash-scroll")
                .max_h(px(l.px(280.)))
                .overflow_y_scroll()
                .child(list),
        )
    }
}
fn is_preset(o: &Value) -> bool {
    let id = o["id"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_lowercase()
        .replace('_', "-");
    let name = o["name"]
        .as_str()
        .unwrap_or("")
        .to_lowercase()
        .replace([' ', '_', '-'], "");
    matches!(id.as_str(), "agent" | "preset" | "agent-preset")
        || matches!(name.as_str(), "agent" | "preset")
}
fn select_values(o: &Value) -> Vec<&Value> {
    o["options"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|v| {
            v["options"]
                .as_array()
                .map(|a| a.iter().collect::<Vec<_>>())
                .unwrap_or_else(|| vec![v])
        })
        .collect()
}
