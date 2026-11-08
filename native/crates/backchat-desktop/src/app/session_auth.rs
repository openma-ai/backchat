//! Source ComposerAuthSetup and independent session auth evidence.
use super::*;
use backchat_core::{product_events::auth, session_auth::SessionAuthState};
use std::time::Instant;
#[derive(Default)]
pub(super) struct ComposerAuthUi {
    pub(super) session: Option<String>,
    pub(super) agent: Option<String>,
    pub(super) refresh: HashMap<String, String>,
    pub(super) waiting: bool,
    pub(super) reconnecting: bool,
    pub(super) error: Option<String>,
    pub(super) probe_started: HashMap<String, Instant>,
    pub(super) auto_opened: HashSet<String>,
    pub(super) focus: Option<FocusHandle>,
    modal_agent: Option<String>,
    pub(super) return_focus: Option<FocusHandle>,
    pub(super) authentication_sessions: HashMap<String, String>,
    pub(super) reconnect_requested: Option<String>,
    pub(super) close_requested: bool,
    dialog_scroll: ScrollHandle,
    dialog_seen: std::rc::Rc<std::cell::RefCell<HashMap<String, bool>>>,
    restart_pending: HashMap<String, std::sync::mpsc::Receiver<Result<Value, Value>>>,
}
pub(super) fn ready(chat: &mut Chat, response: &Value) {
    let explicit = response.get("auth").or_else(|| {
        response
            .get("openma_event")
            .and_then(|v| v["data"].get("auth"))
    });
    chat.auth_state.ready(explicit);
    if let Some(logout) = chat.initialized["agentCapabilities"]["auth"].get("logout") {
        chat.auth_state.supports_logout = Some(logout == &Value::Bool(true) || logout.is_object());
    }
    chat.error = None;
}
/// History can supply auth evidence only while no newer runtime observation exists.
pub(super) fn merge_history(chat: &mut Chat, durable: &SessionAuthState) {
    if chat.auth_state.auth.is_none()
        && chat.auth_state.auth_required.is_none()
        && chat.auth_state.auth_retry_allowed.is_none()
    {
        let live_logout = chat.auth_state.supports_logout;
        chat.auth_state = durable.clone();
        if live_logout.is_some() {
            chat.auth_state.supports_logout = live_logout;
        }
    }
}
pub(super) fn config(chat: &mut Chat, options: &[Value]) {
    chat.auth_state.config_updated(&chat.config, options);
}
pub(super) fn raw_error(chat: &mut Chat, error: &Value, agent: Option<&str>) -> bool {
    let mut payload = json!({"message":error["message"].as_str().unwrap_or("Agent session failed"),"error_details":auth::session_error_details(error)});
    if let Some(value) = error
        .get("auth")
        .or_else(|| error.get("data").and_then(|v| v.get("auth")))
    {
        payload["auth"] = value.clone();
    }
    if auth::is_authentication_required(error, agent) || error["code"] == "auth_required" {
        payload["code"] = json!("auth_required");
    }
    let required = chat.auth_state.error(&payload, agent, true);
    if required {
        chat.error = None;
    }
    required
}
pub(super) fn metadata(chat: &mut Chat, kind: &str, event: &Value) {
    if kind == "session_error" {
        raw_error(chat, event.get("error").unwrap_or(event), None);
        return;
    }
    if kind != "openma_event" {
        return;
    }
    let data = &event["data"];
    match event["type"].as_str().unwrap_or("") {
        "session.started" => chat.auth_state.canonical_started(data),
        "session.error" => {
            if chat.auth_state.error(
                data,
                data["agent_id"]
                    .as_str()
                    .or(event["source"]["harness"].as_str()),
                true,
            ) {
                chat.error = None;
            }
        }
        "capability.updated"
            if data["sessionUpdate"] == "config_option_update"
                || data["session_update"] == "config_option_update" =>
        {
            let options = data
                .get("configOptions")
                .or(data.get("config_options"))
                .cloned()
                .unwrap_or(Value::Null);
            let options = crate::composer_logic::normalize_options(&options);
            config(chat, &options);
            chat.config = options;
        }
        _ => {}
    }
}
impl Backchat {
    pub(super) fn composer_auth_status(&self) -> (bool, bool) {
        if self.is_openma() {
            return (false, false);
        }
        let empty = SessionAuthState::default();
        let state = self
            .chats
            .get(&self.active)
            .map(|c| &c.auth_state)
            .unwrap_or(&empty);
        let live = self
            .agent_setup
            .inspections
            .get(&self.selected_agent)
            .map(|i| &i.auth);
        let pending = self.composer_live_probe_pending(&self.selected_agent);
        (state.needed(live, pending), state.checking(pending))
    }
    pub(super) fn composer_auth_input_presentation(
        &self,
    ) -> (bool, Option<String>, Option<String>) {
        let (needed, checking) = self.composer_auth_status();
        let text = if checking && !self.selected_agent.is_empty() {
            let slow = self
                .composer_auth_ui
                .probe_started
                .get(&self.selected_agent)
                .is_some_and(|start| start.elapsed().as_millis() >= 12_000);
            let harness = self
                .agents
                .iter()
                .find(|a| a.id == self.selected_agent)
                .map(|a| a.label.as_str())
                .unwrap_or(&self.selected_agent);
            Some(
                self.translated(if slow {
                    "chat.harnessProbeSlow"
                } else {
                    "chat.harnessProbeChecking"
                })
                .replace("{harness}", harness),
            )
        } else {
            None
        };
        (
            needed,
            if checking {
                Some(String::new())
            } else if needed {
                Some(self.translated("chat.signInToChat"))
            } else {
                None
            },
            text,
        )
    }
    pub(super) fn composer_auth_blocks_send(&self) -> bool {
        let (needed, checking) = self.composer_auth_status();
        needed || checking
    }
}
impl Backchat {
    pub(super) fn open_composer_auth(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.composer_auth_ui.return_focus = w.focused(cx);
        self.composer_auth_ui.session = Some(self.active.clone());
        self.composer_auth_ui.agent = Some(self.selected_agent.clone());
        self.composer_auth_ui.modal_agent = Some(self.selected_agent.clone());
        self.composer_auth_ui.error = None;
        self.composer_auth_ui.waiting = false;
        self.popup = None;
        self.open_agent_auth(self.selected_agent.clone(), cx);
        let focus = self
            .composer_auth_ui
            .focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        w.focus(&focus);
        if let Some(input) = self.composer_auth_initial_focus(cx) {
            w.focus(&input);
        }
        cx.notify();
    }
    pub(super) fn close_composer_auth(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.composer_auth_ui.reconnecting || self.composer_auth_operation_busy() {
            return;
        }
        self.dismiss_composer_auth(w, cx);
    }
    pub(super) fn dismiss_composer_auth(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.composer_auth_ui.session = None;
        self.composer_auth_ui.agent = None;
        self.close_agent_auth();
        self.composer_auth_ui.modal_agent = None;
        if let Some(focus) = self.composer_auth_ui.return_focus.take() {
            w.focus(&focus);
        } else {
            w.focus(&self.input.read(cx).focus);
        }
        cx.notify();
    }
    pub(super) fn refresh_composer_auth(&mut self, cx: &mut Context<Self>) {
        self.composer_auth_ui.error = None;
        self.composer_auth_ui
            .refresh
            .insert(self.selected_agent.clone(), self.active.clone());
        self.inspect_agent(self.selected_agent.clone(), cx);
    }
    pub(super) fn render_composer_auth_controls(&self, cx: &Context<Self>) -> Div {
        let (needed, _) = self.composer_auth_status();
        if !needed {
            return div();
        }
        let busy = self
            .composer_auth_ui
            .refresh
            .contains_key(&self.selected_agent)
            || self.composer_auth_ui.reconnecting;
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                self.named_button(
                    "composer-auth-refresh",
                    "",
                    self.translated("chat.refreshAuth"),
                    busy,
                )
                .child(icon("refresh.svg", 14.))
                .when(busy, |d| d.opacity(0.5))
                .on_click(cx.listener(move |s, _, _, cx| {
                    if !busy {
                        s.refresh_composer_auth(cx);
                    }
                })),
            )
            .child(
                self.named_button(
                    "composer-auth-signin",
                    "",
                    self.translated("chat.signIn"),
                    busy,
                )
                .flex()
                .items_center()
                .gap_1()
                .child(icon("log-in.svg", 14.))
                .child(self.translated("chat.signIn"))
                .when(busy, |d| d.opacity(0.5))
                .on_click(cx.listener(move |s, _, w, cx| {
                    if !busy {
                        s.open_composer_auth(w, cx);
                    }
                })),
            )
    }
    pub(super) fn render_composer_auth_dialog(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let id = self.auth_dialog_agent()?;
        if !self.composer_auth_dialog_selected(id) {
            return None;
        }
        let agent = self.agents.iter().find(|a| &a.id == id)?;
        let l = self.layout();
        Some(
            div()
                .id("composer-auth-overlay")
                .when_some(self.composer_auth_ui.focus.as_ref(), |d, f| {
                    d.track_focus(f)
                })
                .absolute()
                .inset_0()
                .flex()
                .items_start()
                .justify_center()
                .pt(px(self.viewport_height * 0.18))
                .child(crate::backdrop::dialog_backdrop_scaled(l.scale))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, w, cx| s.close_composer_auth(w, cx)),
                )
                .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                    if e.keystroke.key == "tab"
                        && !e.keystroke.modifiers.platform
                        && !e.keystroke.modifiers.control
                        && !e.keystroke.modifiers.alt
                    {
                        if let Some(container) = s.composer_auth_ui.focus.as_ref() {
                            for _ in 0..128 {
                                if e.keystroke.modifiers.shift {
                                    w.focus_prev();
                                } else {
                                    w.focus_next();
                                }
                                if container.contains_focused(w, cx) {
                                    break;
                                }
                            }
                        }
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if e.keystroke.key == "escape" {
                        s.close_composer_auth(w, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(crate::accessibility::modal(
                    "composer-auth-modal",
                    self.translated("auth.setupTitle")
                        .replace("{agent}", &agent.label),
                    self.translated("auth.setupDescription"),
                    div()
                        .relative()
                        .w(px(l.px(672.)))
                        .max_w(px(self.viewport_width))
                        .id("composer-auth-dialog")
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(crate::backdrop::dialog_surface_ring_scaled(
                            self.theme.fg,
                            l.px(12.),
                            l.scale,
                        ))
                        .child(
                            div()
                                .id("composer-auth-dialog-scroll")
                                .max_h(px((self.viewport_height * 0.82 - l.px(16.)).max(0.)))
                                .overflow_hidden()
                                .track_scroll(&self.composer_auth_ui.dialog_scroll)
                                .child(self.agent_auth_panel(agent, cx)),
                        )
                        .into_any_element(),
                ))
                .into_any_element(),
        )
    }
    pub(crate) fn composer_auth_test_snapshot(&self, cx: &App) -> Value {
        let (needed, checking) = self.composer_auth_status();
        json!({"dialogScrollTop":-f32::from(self.composer_auth_ui.dialog_scroll.offset().y),"dialogMaxScroll":f32::from(self.composer_auth_ui.dialog_scroll.max_offset().height),"active":self.active,"state":self.chats.get(&self.active).map(|c|&c.auth_state),"needed":needed,"checking":checking,"inputPresentation":self.composer_auth_input_presentation(),"form":self.auth_form_test_snapshot(cx),"dialog":self.composer_auth_ui.agent,"refreshing":self.composer_auth_ui.refresh,"reconnecting":self.composer_auth_ui.reconnecting,"error":self.composer_auth_ui.error})
    }
}

impl Backchat {
    pub(super) fn sync_composer_auth(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.agent_setup
            .apply_auth_metrics(self.layout(), self.theme, cx);
        let dialog = self.auth_dialog_agent().cloned();
        if dialog != self.composer_auth_ui.modal_agent {
            self.composer_auth_ui
                .dialog_scroll
                .set_offset(point(px(0.), px(0.)));
            self.composer_auth_ui.dialog_seen.borrow_mut().clear();
            if dialog.is_some() {
                if self.composer_auth_ui.modal_agent.is_none() {
                    self.composer_auth_ui.return_focus = w.focused(cx);
                }
                let focus = self
                    .composer_auth_ui
                    .focus
                    .get_or_insert_with(|| cx.focus_handle())
                    .clone();
                w.focus(&focus);
                if let Some(input) = self.composer_auth_initial_focus(cx) {
                    w.focus(&input);
                }
            } else if let Some(focus) = self.composer_auth_ui.return_focus.take() {
                w.focus(&focus);
            }
            self.composer_auth_ui.modal_agent = dialog;
        }
        if self.composer_auth_ui.close_requested {
            self.composer_auth_ui.close_requested = false;
            self.close_composer_auth(w, cx);
        }
        if self.is_openma() || !matches!(self.page, Page::Chat) {
            return;
        }
        let required = self
            .chats
            .get(&self.active)
            .is_some_and(|c| c.auth_state.auth_required == Some(true));
        if required {
            if self
                .composer_auth_ui
                .auto_opened
                .insert(self.active.clone())
            {
                self.open_composer_auth(w, cx);
            }
        } else {
            self.composer_auth_ui.auto_opened.remove(&self.active);
        }
        if self.composer_live_probe_pending(&self.selected_agent) {
            self.composer_auth_ui
                .probe_started
                .entry(self.selected_agent.clone())
                .or_insert_with(Instant::now);
        } else {
            self.composer_auth_ui
                .probe_started
                .remove(&self.selected_agent);
        }
    }
    pub(super) fn composer_auth_completed(&mut self, agent: &str) {
        if let Some(session) = self
            .composer_auth_ui
            .authentication_sessions
            .remove(agent)
            .or_else(|| {
                (self.composer_auth_ui.agent.as_deref() == Some(agent))
                    .then(|| self.composer_auth_ui.session.clone())
                    .flatten()
            })
        {
            self.composer_auth_ui.refresh.insert(agent.into(), session);
            self.composer_auth_ui.waiting = true;
        }
    }
    pub(super) fn composer_auth_inspection(
        &mut self,
        agent: &str,
        result: Result<&Value, &str>,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.composer_auth_ui.refresh.remove(agent) else {
            return;
        };
        match result {
            Ok(value) if value["status"] == "configured" => {
                if session.starts_with("draft") {
                    self.chats.entry(session).or_default().auth_state.clear();
                    self.composer_auth_ui.agent = None;
                    self.composer_auth_ui.session = None;
                    self.composer_auth_ui.waiting = false;
                    self.close_agent_auth();
                } else {
                    self.composer_auth_ui.reconnect_requested = Some(session);
                    self.composer_auth_ui.reconnecting = true;
                    self.composer_auth_ui.error = None;
                }
            }
            Ok(_) => {}
            Err(error) => {
                self.composer_auth_ui.waiting = false;
                self.composer_auth_ui.error = Some(error.into());
            }
        }
        cx.notify();
    }
}

impl Backchat {
    pub(super) fn poll_composer_auth(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.composer_auth_ui.reconnect_requested.take() {
            let result = (|| -> anyhow::Result<_> {
                let row = self
                    .store
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("Session store is unavailable"))?
                    .get_session(&session)?
                    .ok_or_else(|| anyhow::anyhow!("no such session"))?;
                let agent = discover_agents(&self.root, &self.config)
                    .into_iter()
                    .find(|a| a.id == row.agent_id)
                    .ok_or_else(|| anyhow::anyhow!("Unknown agent {}", row.agent_id))?;
                let mut options = self.session_options(&session, &agent.id);
                options.additional_directories = row
                    .additional_directories
                    .clone()
                    .unwrap_or_default()
                    .into_iter()
                    .map(PathBuf::from)
                    .collect();
                if let Some(policy) = row
                    .permission_policy
                    .as_ref()
                    .and_then(|p| serde_json::from_value(json!(p)).ok())
                {
                    options.permission_policy = Some(policy);
                }
                let start = StartSession {
                    local_id: session.clone(),
                    agent: AgentCommand {
                        program: agent.command,
                        args: agent.args,
                        env: agent.env.into_iter().collect(),
                    },
                    cwd: PathBuf::from(row.cwd),
                    acp_session_id: (!row.acp_session_id.is_empty()).then_some(row.acp_session_id),
                    mcp_servers: self.config["mcp_servers"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default(),
                };
                self.runtime
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("Agent runtime is unavailable"))?
                    .sender()
                    .restart_session(start, options, backchat_core::runtime::RestartMode::Now)
            })();
            match result {
                Ok(receiver) => {
                    self.composer_auth_ui
                        .restart_pending
                        .insert(session, receiver);
                }
                Err(error) => {
                    self.composer_auth_ui.reconnecting = false;
                    self.composer_auth_ui.error = Some(error.to_string());
                }
            }
            cx.notify();
        }
        let results = self
            .composer_auth_ui
            .restart_pending
            .iter()
            .filter_map(|(id, receiver)| match receiver.try_recv() {
                Ok(result) => Some((id.clone(), result)),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some((
                    id.clone(),
                    Err(json!({"message":"Session restart did not complete"})),
                )),
            })
            .collect::<Vec<_>>();
        for (session, result) in results {
            self.composer_auth_ui.restart_pending.remove(&session);
            self.composer_auth_ui.reconnecting = false;
            match result {
                Ok(value) if value["status"] == "restarted" => {
                    self.chats
                        .entry(session.clone())
                        .or_default()
                        .auth_state
                        .clear();
                    self.composer_auth_ui.waiting = false;
                    self.composer_auth_ui.error = None;
                    if self.composer_auth_ui.session.as_deref() == Some(&session) {
                        self.composer_auth_ui.session = None;
                        self.composer_auth_ui.agent = None;
                        self.close_agent_auth();
                    }
                }
                Ok(_) => {
                    self.composer_auth_ui.error = Some(
                        "The session is still running. Check sign-in again when it stops.".into(),
                    )
                }
                Err(error) => {
                    self.composer_auth_ui.error = Some(
                        error["message"]
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| error.to_string()),
                    )
                }
            }
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn live_logout_error_retains_auth_metadata_and_clears_generic_error() {
        let mut chat = Chat::default();
        chat.error = Some("old generic error".into());
        let evidence = json!({"code":-32000,"message":"Logged out. Sign in again to continue.","data":{"auth":{"status":"needs-auth","message":"Logged out. Sign in again to continue.","supportsLogout":true}}});
        assert!(raw_error(&mut chat, &evidence, Some("fixture")));
        assert_eq!(chat.auth_state.auth_required, Some(true));
        assert_eq!(chat.auth_state.supports_logout, Some(true));
        assert!(chat.error.is_none());
        assert_eq!(
            chat.auth_state.auth.as_ref().unwrap()["message"],
            evidence["message"]
        );
    }
    #[::core::prelude::v1::test]
    fn ready_recognizes_both_original_logout_capability_shapes() {
        for capability in [json!(true), json!({})] {
            let mut chat = Chat::default();
            chat.initialized = json!({"agentCapabilities":{"auth":{"logout":capability}}});
            ready(&mut chat, &json!({}));
            assert_eq!(chat.auth_state.supports_logout, Some(true));
        }
    }
    #[::core::prelude::v1::test]
    fn canonical_auth_is_replayed_without_a_turn_identifier() {
        let mut chat = Chat::default();
        metadata(
            &mut chat,
            "openma_event",
            &json!({"type":"session.error","data":{"code":"auth_required","message":"Sign in","auth":{"status":"needs-auth","message":"Sign in","methods":[{"id":"browser"}]}}}),
        );
        assert_eq!(chat.auth_state.auth_required, Some(true));
        assert_eq!(
            chat.auth_state.auth.as_ref().unwrap()["methods"][0]["id"],
            "browser"
        );
    }
    #[::core::prelude::v1::test]
    fn cold_auth_history_is_adopted_without_overwriting_new_live_recovery() {
        let mut durable = SessionAuthState::default();
        durable.error(
            &json!({"code":"auth_required","message":"Sign in"}),
            None,
            true,
        );
        let mut chat = Chat::default();
        merge_history(&mut chat, &durable);
        assert_eq!(chat.auth_state.auth_required, Some(true));
        ready(&mut chat, &json!({}));
        merge_history(&mut chat, &durable);
        assert_eq!(chat.auth_state.auth_required, Some(false));
        assert_eq!(
            chat.auth_state.auth.as_ref().unwrap()["status"],
            "configured"
        );
    }
}

impl Backchat {
    /// Focus centers an offscreen field; cmdk's selected row uses nearest-edge
    /// scrolling. CSS overflow:hidden clips wheel scrolling but permits these.
    pub(in crate::app) fn auth_scroll_marker(
        &self,
        key: String,
        focus: Option<FocusHandle>,
        selected: Option<bool>,
    ) -> AnyElement {
        let scroll = self.composer_auth_ui.dialog_scroll.clone();
        let seen = self.composer_auth_ui.dialog_seen.clone();
        canvas(
            move |bounds, w, cx| {
                let active = selected.unwrap_or_else(|| {
                    focus
                        .as_ref()
                        .or(w.parent_element_focus_handle(cx).as_ref())
                        .is_some_and(|f| f.is_focused(w))
                });
                let previous = seen
                    .borrow_mut()
                    .insert(key.clone(), active)
                    .unwrap_or(false);
                if !active || previous {
                    return;
                }
                let viewport = scroll.bounds();
                if viewport.size.height <= px(0.) {
                    return;
                }
                let delta = if bounds.top() < viewport.top() || bounds.bottom() > viewport.bottom()
                {
                    if selected.is_some() {
                        if bounds.top() < viewport.top() {
                            viewport.top() - bounds.top()
                        } else {
                            viewport.bottom() - bounds.bottom()
                        }
                    } else {
                        viewport.center().y - bounds.center().y
                    }
                } else {
                    px(0.)
                };
                if delta != px(0.) {
                    scroll.set_offset(scroll.offset() + point(px(0.), delta));
                    w.defer(cx, |w, _| w.refresh());
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .size_full()
        .into_any_element()
    }
}
