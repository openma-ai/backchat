//! Source SessionRuntimeUpdateControl: process-version notices and explicit restart.
use super::*;
mod toast_stack;
use backchat_core::runtime::RestartMode;
use std::{
    collections::HashMap,
    sync::mpsc,
    time::{Duration, Instant},
};
type StatusReply = mpsc::Receiver<Result<Option<Value>, String>>;
#[derive(Default)]
struct Query {
    status: Option<Value>,
    fetched: Option<Instant>,
    invalidated: bool,
    generation: u64,
    pending: Option<(u64, StatusReply)>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Installed,
    Restarting,
    Queued,
    Success,
    Error,
    GenericError,
    GenericSuccess,
}
impl Kind {
    fn is_generic(self) -> bool {
        matches!(self, Self::GenericError | Self::GenericSuccess)
    }
}
struct Toast {
    session: String,
    kind: Kind,
    detail: Option<String>,
    focus: FocusHandle,
    action: FocusHandle,
    close: FocusHandle,
}
#[derive(Default)]
pub(super) struct RuntimeUpdates {
    queries: HashMap<String, Query>,
    restarts: HashMap<String, mpsc::Receiver<Result<Value, Value>>>,
    toasts: Vec<Toast>,
    active: String,
    window_active: bool,
    focused_snapshot: Option<String>,
    stack: toast_stack::Shared,
    generic_stack: toast_stack::Shared,
    generic_selection: std::rc::Rc<std::cell::RefCell<crate::selection::TextSelection>>,
    selection: std::rc::Rc<std::cell::RefCell<crate::selection::TextSelection>>,
}
impl Backchat {
    pub(super) fn invalidate_runtime_updates(&mut self) {
        for q in self.runtime_updates.queries.values_mut() {
            q.invalidated = true;
            q.generation += 1;
        }
    }
    fn runtime_update_id(&self) -> Option<String> {
        (matches!(self.page, Page::Chat)
            && !self.active.starts_with("draft")
            && !self.active.starts_with("openma:")
            && self.sessions.iter().any(|r| r.id == self.active))
        .then(|| self.active.clone())
    }
    pub(super) fn runtime_update_focus(&mut self, w: &mut Window) {
        for generic in [false, true] {
            let state = if generic {
                &self.runtime_updates.generic_stack
            } else {
                &self.runtime_updates.stack
            };
            let mut state = state.borrow_mut();
            state.clock(Instant::now());
            state.hidden = toast_stack::hidden(w);
            if !self
                .runtime_updates
                .toasts
                .iter()
                .any(|t| (t.kind.is_generic()) == generic)
            {
                if let Some(previous) = state.previous_focus.take() {
                    previous.focus(w);
                }
            }
        }
        self.runtime_updates.focused_snapshot = self.runtime_toast_focused(w);
        let active = w.is_window_active();
        if active && !self.runtime_updates.window_active {
            if let Some(id) = self.runtime_update_id() {
                let q = self.runtime_updates.queries.entry(id).or_default();
                if q.fetched
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
                {
                    q.invalidated = true;
                }
            }
        }
        self.runtime_updates.window_active = active;
    }
    pub(super) fn show_error_toast(&mut self, message: String, cx: &mut Context<Self>) {
        self.show_generic_toast(message, Kind::GenericError, cx);
    }
    pub(super) fn show_success_toast(&mut self, message: String, cx: &mut Context<Self>) {
        self.show_generic_toast(message, Kind::GenericSuccess, cx);
    }
    fn show_generic_toast(&mut self, message: String, kind: Kind, cx: &mut Context<Self>) {
        let id = format!("generic-{}", uuid::Uuid::new_v4());
        let mut state = self.runtime_updates.generic_stack.borrow_mut();
        state.bottom = true;
        if state.focus.is_none() {
            state.focus = Some(cx.focus_handle());
        }
        state.put(
            &format!("{id}:false"),
            true,
            Some(Duration::from_millis(4000)),
        );
        drop(state);
        self.runtime_updates.toasts.push(Toast {
            session: id,
            kind,
            detail: Some(message),
            focus: cx.focus_handle(),
            action: cx.focus_handle(),
            close: cx.focus_handle(),
        });
        cx.notify();
    }
    fn put_runtime_toast(
        &mut self,
        id: &str,
        kind: Kind,
        detail: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let old = self.runtime_updates.toasts.iter().position(|t| {
            t.session == id && ((t.kind == Kind::Success) == (kind == Kind::Success))
        });
        if self.runtime_updates.stack.borrow().focus.is_none() {
            self.runtime_updates.stack.borrow_mut().focus = Some(cx.focus_handle());
        }
        let key = format!("{id}:{}", kind == Kind::Success);
        let duration = (kind == Kind::Success).then(|| Duration::from_millis(2400));
        if let Some(i) = old {
            let t = &mut self.runtime_updates.toasts[i];
            let changed = t.kind != kind;
            t.kind = kind;
            t.detail = detail;
            self.runtime_updates
                .stack
                .borrow_mut()
                .put(&key, changed, duration);
        } else {
            self.runtime_updates.toasts.push(Toast {
                session: id.into(),
                kind,
                detail,
                focus: cx.focus_handle(),
                action: cx.focus_handle(),
                close: cx.focus_handle(),
            });
            self.runtime_updates
                .stack
                .borrow_mut()
                .put(&key, true, duration);
            if self.runtime_updates.toasts.len() <= 1 {
                self.runtime_updates.stack.borrow_mut().expanded = false;
            }
        }
        cx.notify();
    }
    fn show_runtime_update(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(status) = self
            .runtime_updates
            .queries
            .get(id)
            .and_then(|q| q.status.clone())
        else {
            return;
        };
        if status["restart_pending"] == true {
            self.put_runtime_toast(id, Kind::Queued, None, cx)
        } else if status["restart_required"] == true {
            self.put_runtime_toast(id, Kind::Installed, None, cx)
        }
    }
    fn finish_runtime_restart(&mut self, id: &str, cx: &mut Context<Self>) {
        let version = self.runtime_updates.queries.get_mut(id).and_then(|q| {
            q.invalidated = true;
            q.generation += 1;
            let s = q.status.as_mut()?;
            s["running_version"] = s["installed_version"].clone();
            s["restart_required"] = json!(false);
            s["restart_pending"] = json!(false);
            s["busy"] = json!(false);
            s["installed_version"].as_str().map(str::to_owned)
        });
        self.dismiss_runtime_toast(&format!("{id}:false"));
        self.put_runtime_toast(id, Kind::Success, version, cx);
    }
    pub(super) fn runtime_update_event(&mut self, event: &Event, cx: &mut Context<Self>) {
        // The original listener is mounted only for the current local topbar.
        if self.runtime_update_id().as_deref() != event.local_id() {
            return;
        }
        match event {
            Event::SessionReady { local_id, .. } => {
                let q = self
                    .runtime_updates
                    .queries
                    .entry(local_id.clone())
                    .or_default();
                q.invalidated = true;
                q.generation += 1;
            }
            Event::Response {
                local_id, method, ..
            } if method == "session/restart_pending" => {
                if let Some(s) = self
                    .runtime_updates
                    .queries
                    .get_mut(local_id)
                    .and_then(|q| q.status.as_mut())
                {
                    s["restart_pending"] = json!(true);
                }
                if self.runtime_updates.queries.contains_key(local_id) {
                    self.put_runtime_toast(local_id, Kind::Queued, None, cx);
                }
            }
            Event::Response {
                local_id, method, ..
            } if method == "session/restarted" => {
                if self.runtime_updates.queries.contains_key(local_id) {
                    self.finish_runtime_restart(local_id, cx);
                }
            }
            _ => {}
        }
    }
    pub(super) fn poll_runtime_updates(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let mut changed = false;
        for generic in [false, true] {
            let state = if generic {
                &self.runtime_updates.generic_stack
            } else {
                &self.runtime_updates.stack
            };
            let mut state = state.borrow_mut();
            changed |= state.clock(now);
            let removed = state
                .cards
                .iter()
                .filter(|(_, c)| {
                    c.removed.is_some_and(|at| {
                        now.saturating_duration_since(at) >= Duration::from_millis(200)
                    })
                })
                .map(|(id, _)| id.clone())
                .collect::<Vec<_>>();
            if !removed.is_empty() {
                self.runtime_updates.toasts.retain(|t| {
                    !removed.contains(&format!("{}:{}", t.session, t.kind == Kind::Success))
                });
                for id in removed {
                    state.cards.remove(&id);
                }
                if state.cards.len() <= 1 {
                    state.expanded = false;
                }
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
        let ids = self
            .runtime_updates
            .restarts
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for id in ids {
            let result = match self.runtime_updates.restarts[&id].try_recv() {
                Ok(r) => Some(r),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(
                    json!({"message":"Agent restart stopped before completing"}),
                )),
                Err(_) => None,
            };
            if let Some(result) = result {
                self.runtime_updates.restarts.remove(&id);
                match result {
                    Ok(r) if r["status"] == "pending" => {
                        if let Some(s) = self
                            .runtime_updates
                            .queries
                            .get_mut(&id)
                            .and_then(|q| q.status.as_mut())
                        {
                            s["restart_pending"] = json!(true);
                        }
                        self.put_runtime_toast(&id, Kind::Queued, None, cx);
                    }
                    Ok(_) => self.finish_runtime_restart(&id, cx),
                    Err(e) => self.put_runtime_toast(
                        &id,
                        Kind::Error,
                        e["message"].as_str().map(str::to_owned),
                        cx,
                    ),
                }
            }
        }
        let ids = self
            .runtime_updates
            .queries
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for id in ids {
            let q = self.runtime_updates.queries.get_mut(&id).unwrap();
            let result = q.pending.as_ref().and_then(|(g, r)| match r.try_recv() {
                Ok(v) => Some((*g, v)),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some((*g, Err("Runtime status request stopped".into())))
                }
                Err(_) => None,
            });
            if let Some((generation, result)) = result {
                q.pending = None;
                if generation != q.generation {
                    continue;
                }
                if let Ok(status) = result {
                    let changed = q.status != status;
                    q.status = status;
                    q.fetched = Some(Instant::now());
                    if changed
                        && self.runtime_updates.active == id
                        && !self.runtime_updates.restarts.contains_key(&id)
                    {
                        if q.status.as_ref().is_some_and(|s| {
                            s["restart_required"] == true || s["restart_pending"] == true
                        }) {
                            self.show_runtime_update(&id, cx)
                        } else {
                            let dismiss = self.runtime_updates.toasts.iter().any(|t| {
                                t.session == id && t.kind != Kind::Success && t.kind != Kind::Error
                            });
                            if dismiss {
                                self.dismiss_runtime_toast(&format!("{id}:false"));
                            }
                        }
                    }
                    cx.notify();
                }
            }
        }
        let id = self.runtime_update_id().unwrap_or_default();
        let changed = id != self.runtime_updates.active;
        self.runtime_updates.active = id.clone();
        if id.is_empty() {
            return;
        }
        let q = self.runtime_updates.queries.entry(id.clone()).or_default();
        if changed
            && (q
                .fetched
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(5)))
        {
            q.invalidated = true;
        }
        let fetch = q.pending.is_none() && (q.invalidated || q.fetched.is_none());
        if fetch {
            q.invalidated = false;
            if let Some(runtime) = &self.runtime {
                if let Ok(rx) = runtime
                    .sender()
                    .runtime_version_status(&id, self.root.clone())
                {
                    q.pending = Some((q.generation, rx));
                }
            }
        }
        if changed {
            self.show_runtime_update(&id, cx);
        }
    }
    fn request_runtime_restart(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.runtime_updates.restarts.contains_key(id) {
            return;
        }
        let busy = self
            .runtime_updates
            .queries
            .get(id)
            .and_then(|q| q.status.as_ref())
            .is_some_and(|s| s["busy"] == true);
        self.put_runtime_toast(id, Kind::Restarting, None, cx);
        let result = (|| -> anyhow::Result<_> {
            let row = self
                .store
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Session store is unavailable"))?
                .get_session(id)?
                .ok_or_else(|| anyhow::anyhow!("no such session"))?;
            let agent = discover_agents(&self.root, &self.config)
                .into_iter()
                .find(|a| a.id == row.agent_id)
                .ok_or_else(|| anyhow::anyhow!("Unknown agent {}", row.agent_id))?;
            let mut options = self.session_options(id, &agent.id);
            options.additional_directories = row
                .additional_directories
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
                local_id: id.into(),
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
                .restart_session(
                    start,
                    options,
                    if busy {
                        RestartMode::AfterTurn
                    } else {
                        RestartMode::Now
                    },
                )
        })();
        match result {
            Ok(rx) => {
                self.runtime_updates.restarts.insert(id.into(), rx);
            }
            Err(e) => self.put_runtime_toast(id, Kind::Error, Some(e.to_string()), cx),
        }
    }
    pub(super) fn render_runtime_update_control(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let id = self.runtime_update_id()?;
        let status = self.runtime_updates.queries.get(&id)?.status.as_ref()?;
        let pending = status["restart_pending"] == true;
        if !pending && status["restart_required"] != true {
            return None;
        }
        let label = if pending {
            self.tr("ACP restart queued", "已安排 ACP 重启")
        } else {
            self.tr(
                "ACP update installed — restart required",
                "ACP 更新已安装，需要重启",
            )
        };
        let l = self.layout();
        let t = self.theme;
        Some(
            self.named_button("session-runtime-update", "", label, false)
                .h(px(l.px(28.)))
                .px(px(l.px(8.)))
                .gap(px(l.px(6.)))
                .text_size(px(l.px(12.)))
                .text_color(t.feedback.warning)
                .child(icon("refresh.svg", l.px(14.)))
                .child(if pending {
                    self.tr("Restart queued", "已安排重启")
                } else {
                    self.tr("Restart ACP", "重启 ACP")
                })
                .on_click(cx.listener(move |s, _, _, cx| s.show_runtime_update(&id, cx)))
                .into_any_element(),
        )
    }
    pub(super) fn render_runtime_update_toasts(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.runtime_updates.toasts.is_empty() {
            return None;
        }
        let l = self.layout();
        let rail = self.visible_side_rail_width().unwrap_or_else(|| {
            if self.page == Page::Chat
                && (self.browser_panel.visible
                    || self.render_mcp_apps_side(cx).is_some()
                    || self.right)
            {
                self.browser_panel.width
            } else {
                0.
            }
        });
        let mobile = self.viewport_width <= 600.;
        let width = if mobile {
            self.viewport_width - 32.
        } else {
            l.px(356.)
        };
        let mut hosts = div().absolute().inset_0();
        for generic in [false, true] {
            let state = if generic {
                &self.runtime_updates.generic_stack
            } else {
                &self.runtime_updates.stack
            };
            let selection = if generic {
                &self.runtime_updates.generic_selection
            } else {
                &self.runtime_updates.selection
            };
            let keys = self
                .runtime_updates
                .toasts
                .iter()
                .rev()
                .filter(|t| (t.kind.is_generic()) == generic)
                .map(|t| format!("{}:{}", t.session, t.kind == Kind::Success))
                .collect::<Vec<_>>();
            if keys.is_empty() {
                continue;
            }
            let Some(focus) = state.borrow().focus.clone() else {
                continue;
            };
            let mut host = div()
                .id(if generic {
                    "generic-toaster"
                } else {
                    "runtime-update-toaster"
                })
                .absolute()
                .w(px(width))
                .track_focus(&focus);
            host = if generic {
                host.bottom(px(if mobile { 16. } else { 24. }))
                    .right(px(if mobile { 16. } else { 24. }))
            } else {
                host.top(px(if mobile {
                    16.
                } else {
                    l.shell.stage_inset + l.px(58.)
                }))
                .right(px(if mobile {
                    16.
                } else {
                    rail + l.shell.stage_inset + l.px(12.)
                }))
            };
            hosts = hosts.child(
                host.child(crate::accessibility::semantic_marker(
                    if generic {
                        "generic-notifications"
                    } else {
                        "runtime-notifications"
                    },
                    accesskit::Role::Region,
                    self.tr("Notifications alt+T", "通知 alt+T"),
                ))
                .child(toast_stack::ToastStack {
                    view: cx.entity().downgrade(),
                    keys,
                    state: state.clone(),
                    selection: selection.clone(),
                    width,
                }),
            );
        }
        Some(hosts.into_any_element())
    }
    fn runtime_toast_focused_host(&self, w: &Window) -> Option<bool> {
        for generic in [false, true] {
            let state = if generic {
                &self.runtime_updates.generic_stack
            } else {
                &self.runtime_updates.stack
            };
            if state
                .borrow()
                .focus
                .as_ref()
                .is_some_and(|f| f.is_focused(w))
                || self
                    .runtime_updates
                    .toasts
                    .iter()
                    .filter(|t| (t.kind.is_generic()) == generic)
                    .any(|t| {
                        t.focus.is_focused(w) || t.close.is_focused(w) || t.action.is_focused(w)
                    })
            {
                return Some(generic);
            }
        }
        None
    }
    fn runtime_toast_focused(&self, w: &Window) -> Option<String> {
        for (generic, state) in [
            (false, &self.runtime_updates.stack),
            (true, &self.runtime_updates.generic_stack),
        ] {
            if state
                .borrow()
                .focus
                .as_ref()
                .is_some_and(|f| f.is_focused(w))
            {
                return Some(if generic { "generic-list" } else { "list" }.into());
            }
        }
        for toast in &self.runtime_updates.toasts {
            let key = format!("{}:{}", toast.session, toast.kind == Kind::Success);
            for (part, focus) in [
                ("item", &toast.focus),
                ("close", &toast.close),
                ("action", &toast.action),
            ] {
                if focus.is_focused(w) {
                    return Some(format!("{key}:{part}"));
                }
            }
        }
        None
    }
    pub(super) fn collapse_runtime_toasts(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(generic) = self.runtime_toast_focused_host(w) else {
            return false;
        };
        let mut state = if generic {
            self.runtime_updates.generic_stack.borrow_mut()
        } else {
            self.runtime_updates.stack.borrow_mut()
        };
        state.clock(Instant::now());
        state.expanded = false;
        cx.notify();
        true
    }
    pub(super) fn runtime_toast_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.runtime_updates.toasts.is_empty() {
            return false;
        }
        let focused_host = self.runtime_toast_focused_host(w);
        let inside = focused_host.is_some();
        // Both source Toasters register Alt+T; the later default host receives focus.
        let generic = focused_host.unwrap_or_else(|| {
            self.runtime_updates
                .toasts
                .iter()
                .any(|t| t.kind.is_generic())
        });
        let stack = if generic {
            self.runtime_updates.generic_stack.clone()
        } else {
            self.runtime_updates.stack.clone()
        };
        let selection = if generic {
            self.runtime_updates.generic_selection.clone()
        } else {
            self.runtime_updates.selection.clone()
        };
        if e.keystroke.key == "tab" && inside {
            let mut order = Vec::new();
            for toast in self
                .runtime_updates
                .toasts
                .iter()
                .rev()
                .filter(|t| (t.kind.is_generic()) == generic)
            {
                order.push(toast.focus.clone());
                if !matches!(
                    toast.kind,
                    Kind::Restarting | Kind::GenericError | Kind::GenericSuccess
                ) {
                    order.push(toast.close.clone());
                }
                if toast.kind == Kind::Installed {
                    order.push(toast.action.clone());
                }
            }
            let current = order.iter().position(|f| f.is_focused(w));
            let next = if e.keystroke.modifiers.shift {
                current.and_then(|i| i.checked_sub(1))
            } else {
                Some(current.map_or(0, |i| i + 1)).filter(|i| *i < order.len())
            };
            if let Some(i) = next {
                order[i].focus(w);
            } else if let Some(previous) = stack.borrow_mut().previous_focus.take() {
                previous.focus(w);
            }
            cx.stop_propagation();
            cx.notify();
            return true;
        }
        if e.keystroke.modifiers.platform && e.keystroke.key == "c" && inside {
            if let Some(selected) = selection.borrow().selected() {
                cx.write_to_clipboard(ClipboardItem::new_string(selected.text));
                cx.stop_propagation();
                return true;
            }
        }
        if e.keystroke.modifiers.alt && e.keystroke.key.eq_ignore_ascii_case("t") {
            let mut state = stack.borrow_mut();
            state.clock(Instant::now());
            state.expanded = true;
            if !inside {
                state.previous_focus = w.focused(cx);
            }
            if let Some(f) = &state.focus {
                f.focus(w);
            }
            cx.stop_propagation();
            cx.notify();
            true
        } else if e.keystroke.key == "escape" && inside {
            self.collapse_runtime_toasts(w, cx);
            cx.stop_propagation();
            true
        } else {
            false
        }
    }
    fn dismiss_runtime_toast(&mut self, key: &str) {
        self.runtime_updates.stack.borrow_mut().dismiss(key, None);
    }
    fn runtime_toast_row(
        &self,
        key: &str,
        frame: Option<toast_stack::Frame>,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let toast = self
            .runtime_updates
            .toasts
            .iter()
            .find(|t| format!("{}:{}", t.session, t.kind == Kind::Success) == key)?;
        let t = self.theme;
        let l = self.layout();
        let generic = toast.kind.is_generic();
        let selection = if generic {
            self.runtime_updates.generic_selection.clone()
        } else {
            self.runtime_updates.selection.clone()
        };
        let stack = if generic {
            self.runtime_updates.generic_stack.clone()
        } else {
            self.runtime_updates.stack.clone()
        };
        let content_opacity = frame.map_or(1., |f| f.content);
        let status = self
            .runtime_updates
            .queries
            .get(&toast.session)
            .and_then(|q| q.status.as_ref());
        let (title, description, graphic, color) = match toast.kind {
            Kind::Installed => {
                let text = if let Some((a, b)) = status.and_then(|s| {
                    s["running_version"]
                        .as_str()
                        .zip(s["installed_version"].as_str())
                }) {
                    if self.zh() {
                        format!("{a} → {b}。重启此任务后生效。")
                    } else {
                        format!("{a} → {b}. Restart this task to use it.")
                    }
                } else {
                    self.tr(
                        "Restart this task to use the newly installed ACP version.",
                        "重启此任务以使用新安装的 ACP 版本。",
                    )
                    .into()
                };
                (
                    self.tr("ACP update installed", "ACP 更新已安装"),
                    text,
                    "agent-brand/triangle-alert.svg",
                    t.feedback.warning,
                )
            }
            Kind::Restarting => (
                self.tr("Restarting ACP…", "正在重启 ACP…"),
                self.tr(
                    "The task will resume with its existing context.",
                    "任务将保留现有上下文并继续。",
                )
                .into(),
                "refresh.svg",
                t.muted,
            ),
            Kind::Queued => (
                self.tr("ACP restart queued", "已安排 ACP 重启"),
                self.tr(
                    "This task will switch ACP processes after the current turn.",
                    "当前轮次结束后，任务将切换到新的 ACP 进程。",
                )
                .into(),
                "info.svg",
                t.fg,
            ),
            Kind::Success => {
                let text = toast
                    .detail
                    .as_ref()
                    .map(|v| {
                        if self.zh() {
                            format!("此任务现已使用 {v}。")
                        } else {
                            format!("{v} is now in use for this task.")
                        }
                    })
                    .unwrap_or_else(|| {
                        self.tr(
                            "The updated ACP process is now in use for this task.",
                            "此任务现已使用更新后的 ACP 进程。",
                        )
                        .into()
                    });
                (
                    self.tr("ACP restarted", "ACP 已重启"),
                    text,
                    "agent-brand/circle-check.svg",
                    t.feedback.success,
                )
            }
            Kind::GenericSuccess => (
                toast.detail.as_deref().unwrap_or(""),
                String::new(),
                "agent-brand/circle-check.svg",
                t.feedback.success,
            ),
            Kind::GenericError => (
                toast.detail.as_deref().unwrap_or(""),
                String::new(),
                "agent-brand/octagon-x.svg",
                t.danger,
            ),
            Kind::Error => (
                self.tr("Couldn’t restart ACP", "ACP 重启失败"),
                toast.detail.clone().unwrap_or_else(|| {
                    self.tr(
                        "Open the update notice and try again.",
                        "请打开更新提示后重试。",
                    )
                    .into()
                }),
                "agent-brand/octagon-x.svg",
                t.danger,
            ),
        };
        let weak = cx.entity().downgrade();
        let focus = toast.focus.clone();
        let scope = crate::selection::Scope {
            text_system: cx.text_system().clone(),
            state: selection.clone(),
            session: toast.session.clone(),
            turn: format!("toast-{key}"),
            surface: format!("toast-{key}"),
            annotation_surface: String::new(),
            separator: "\n",
            changed: std::rc::Rc::new(move |w, cx| {
                focus.focus(w);
                let _ = weak.update(cx, |_, cx| cx.notify());
            }),
            open_link: std::rc::Rc::new(|_, _, _| {}),
        };
        let run = |text: &str, color: Hsla, weight: FontWeight| {
            let mut f = font(".AppleSystemUIFont");
            f.weight = weight;
            TextRun {
                inline_box: None,
                font_size: None,
                len: text.len(),
                font: f,
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
                letter_spacing: px(0.),
            }
        };
        let selected_title = crate::selection::text(
            &scope,
            "title",
            title.into(),
            vec![run(title, t.fg, FontWeight::MEDIUM)],
            t.fg,
            vec![],
        );
        let selected_description = crate::selection::text(
            &scope,
            "description",
            description.clone(),
            vec![run(&description, t.muted, FontWeight::NORMAL)],
            t.muted,
            vec![],
        );
        let id = toast.session.clone();
        let success = toast.kind == Kind::Success;
        let mut row = div()
            .id(SharedString::from(format!("runtime-toast-{key}")))
            .track_focus(&toast.focus)
            .relative()
            .w_full()
            .flex_shrink_0()
            .opacity(frame.map_or(1., |f| f.opacity))
            .p(px(l.px(16.)))
            .rounded(px(l.control.radius))
            .border_1()
            .border_color(
                if matches!(
                    toast.kind,
                    Kind::Error
                        | Kind::GenericError
                        | Kind::GenericSuccess
                        | Kind::Installed
                        | Kind::Success
                ) {
                    crate::theme::mix(
                        color,
                        t.color("border-strong").unwrap_or(t.border),
                        match toast.kind {
                            Kind::Error | Kind::GenericError => 0.55,
                            Kind::Installed => 0.42,
                            _ => 0.38,
                        },
                        false,
                    )
                } else {
                    t.color("border-strong").unwrap_or(t.border)
                },
            )
            .bg(t.bg)
            .shadow(vec![BoxShadow {
                color: rgba(0x00000047).into(),
                offset: point(px(0.), px(4.)),
                blur_radius: px(8.),
                spread_radius: px(0.),
            }])
            .occlude()
            .flex()
            .items_center()
            .gap(px(l.px(6.)))
            .text_size(px(l.px(13.)))
            .line_height(px(l.px(18.)))
            .child(crate::accessibility::focus_marker(
                format!("runtime-toast-focus-{key}"),
                accesskit::Role::ListItem,
                title,
            ))
            .child(crate::accessibility::semantic_marker(
                format!("runtime-toast-status-{id}-{success}"),
                accesskit::Role::Status,
                if generic {
                    title.to_owned()
                } else {
                    format!("{title}. {description}")
                },
            ))
            .child(
                div()
                    .opacity(content_opacity)
                    .flex_shrink_0()
                    .ml(px(-3.))
                    .mr(px(4.))
                    .size(px(16.))
                    .child(if toast.kind == Kind::Restarting {
                        crate::chat_animation::spinner(
                            format!("runtime-toast-spin-{id}"),
                            t.muted,
                            l.px(16.),
                        )
                    } else {
                        icon(graphic, l.px(16.))
                            .text_color(color)
                            .into_any_element()
                    }),
            )
            .child(
                div()
                    .opacity(content_opacity)
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .line_height(px(19.5))
                            .font_weight(FontWeight::MEDIUM)
                            .child(selected_title),
                    )
                    .when(!generic, |body| {
                        body.child(
                            div()
                                .line_height(px(18.2))
                                .text_color(t.muted)
                                .child(selected_description),
                        )
                    }),
            );
        if toast.kind == Kind::Installed {
            let session = id.clone();
            let busy = status.is_some_and(|s| s["busy"] == true);
            row = row.child(
                self.named_button(
                    format!("runtime-toast-action-{id}"),
                    if busy {
                        self.tr("After this turn", "本轮结束后")
                    } else {
                        self.tr("Restart ACP", "重启 ACP")
                    },
                    if busy {
                        self.tr("After this turn", "本轮结束后")
                    } else {
                        self.tr("Restart ACP", "重启 ACP")
                    },
                    false,
                )
                .track_focus(&toast.action)
                .opacity(content_opacity)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .flex_shrink_0()
                .h(px(l.px(24.)))
                .rounded(px(l.px(4.)))
                .px(px(l.px(8.)))
                .text_size(px(l.px(12.)))
                .bg(t.fg)
                .text_color(t.bg)
                .on_click(cx.listener(move |s, _, _, cx| s.request_runtime_restart(&session, cx))),
            );
        }
        if !matches!(
            toast.kind,
            Kind::Restarting | Kind::GenericError | Kind::GenericSuccess
        ) {
            row = row.child(
                self.named_button(
                    format!("runtime-toast-close-{id}-{success}"),
                    "",
                    self.tr("Close toast", "关闭通知"),
                    false,
                )
                .track_focus(&toast.close)
                .opacity(content_opacity)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .absolute()
                .left(px(-l.px(7.)))
                .top(px(-l.px(7.)))
                .size(px(l.px(20.)))
                .min_w(px(l.px(20.)))
                .p_0()
                .rounded_full()
                .bg(t.bg)
                .border_1()
                .border_color(t.color("border-strong").unwrap_or(t.border))
                .child(icon("x.svg", l.px(12.)))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.dismiss_runtime_toast(&format!("{id}:{success}"));
                    cx.notify();
                })),
            );
        }
        if matches!(
            toast.kind,
            Kind::Installed
                | Kind::Success
                | Kind::Error
                | Kind::GenericError
                | Kind::GenericSuccess
        ) {
            let stripe = if matches!(toast.kind, Kind::Error | Kind::GenericError) {
                3.
            } else {
                2.
            };
            let radius = l.control.radius;
            row = row.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| {
                        w.with_content_mask(
                            Some(ContentMask {
                                bounds: Bounds::new(
                                    bounds.origin,
                                    size(px(stripe), bounds.size.height),
                                ),
                            }),
                            |w| {
                                w.paint_quad(quad(
                                    bounds,
                                    px(radius),
                                    color,
                                    px(0.),
                                    color,
                                    BorderStyle::Solid,
                                ))
                            },
                        );
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            );
        }
        if let Some(frame) = frame {
            row = row.h(px(frame.height));
        }
        if toast.kind != Kind::Restarting {
            let key = key.to_owned();
            row = row.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    selection.borrow_mut().clear();
                    s.transcript_ui.selection.borrow_mut().clear();
                    stack.borrow_mut().down(&key, e.position);
                    cx.notify();
                }),
            );
        }
        Some(row.into_any_element())
    }
    pub(crate) fn runtime_update_snapshot(&self) -> Value {
        json!({"focus":self.runtime_updates.focused_snapshot,"stack":self.runtime_updates.stack.borrow().snapshot(),"genericStack":self.runtime_updates.generic_stack.borrow().snapshot(),"active":self.runtime_updates.active,"states":self.runtime_updates.queries.iter().map(|(id,q)|(id.clone(),q.status.clone())).collect::<HashMap<_,_>>(),"restarting":self.runtime_updates.restarts.keys().collect::<Vec<_>>(),"toasts":self.runtime_updates.toasts.iter().map(|t|json!({"session":t.session,"kind":match t.kind{Kind::Installed=>"installed",Kind::Restarting=>"restarting",Kind::Queued=>"queued",Kind::Success=>"success",Kind::Error=>"error",Kind::GenericError=>"generic-error",Kind::GenericSuccess=>"generic-success"},"detail":t.detail})).collect::<Vec<_>>()})
    }
}
