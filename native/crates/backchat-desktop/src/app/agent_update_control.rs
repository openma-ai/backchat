//! Original sidebar AgentUpdateControl: managed updates, independent of app updates.
use super::*;
use backchat_core::{
    agent_updates::{self, InstallState},
    installer::{Inspection, SetupService},
};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
#[derive(Clone)]
struct UpdateRow {
    agent: AgentInfo,
    state: InstallState,
}
enum Response {
    Catalog {
        generation: u64,
        rows: Vec<UpdateRow>,
    },
    Upgrade {
        id: String,
        result: Result<(UpdateRow, Option<Inspection>), String>,
    },
}
pub(super) struct AgentUpdateControl {
    open: bool,
    loaded: bool,
    loading: bool,
    generation: u64,
    rows: Vec<UpdateRow>,
    active: HashSet<String>,
    errors: HashMap<String, String>,
    expanded: HashSet<String>,
    recent: Option<UpdateRow>,
    tx: mpsc::Sender<Response>,
    rx: mpsc::Receiver<Response>,
    trigger: FocusHandle,
    popup: FocusHandle,
    focus: HashMap<String, FocusHandle>,
    scroll: ScrollHandle,
    icon_masks: Arc<std::sync::Mutex<HashMap<(ImageId, u32), Arc<RenderImage>>>>,
}
impl AgentUpdateControl {
    pub fn new(cx: &mut Context<Backchat>) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            open: false,
            loaded: false,
            loading: false,
            generation: 0,
            rows: vec![],
            active: HashSet::new(),
            errors: HashMap::new(),
            expanded: HashSet::new(),
            recent: None,
            tx,
            rx,
            trigger: cx.focus_handle(),
            popup: cx.focus_handle(),
            focus: HashMap::new(),
            scroll: ScrollHandle::new(),
            icon_masks: Default::default(),
        }
    }
}
fn entry(root: &std::path::Path, config: &Value, agent: &AgentInfo) -> Option<Value> {
    let mut row = backchat_core::agents::registry_entries(root)
        .into_iter()
        .find(|row| row["id"] == agent.id)?;
    if let Some(command) = config["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["id"] == agent.id)
        .and_then(|row| row["command_override"].as_str())
        .filter(|v| !v.is_empty())
    {
        row["spec"]["command"] = json!(command);
    }
    Some(row)
}
impl Backchat {
    pub(super) fn invalidate_agent_updates(&mut self) {
        self.invalidate_runtime_updates();
        self.agent_updates.loaded = false;
        self.agent_updates.generation += 1;
    }
    pub(super) fn poll_agent_updates(&mut self, cx: &mut Context<Self>) {
        for response in self.agent_updates.rx.try_iter().collect::<Vec<_>>() {
            match response {
                Response::Catalog { generation, rows } => {
                    self.agent_updates.loading = false;
                    if generation == self.agent_updates.generation {
                        self.agent_updates.rows = rows;
                        self.agent_updates.loaded = true;
                    }
                }
                Response::Upgrade { id, result } => {
                    self.agent_updates.active.remove(&id);
                    match result {
                        Ok((row, inspection)) => {
                            self.invalidate_runtime_updates();
                            if let Some(existing) = self.agents.iter_mut().find(|a| a.id == id) {
                                *existing = row.agent.clone();
                            } else {
                                self.agents.push(row.agent.clone());
                            }
                            if let Some(existing) = self
                                .agent_updates
                                .rows
                                .iter_mut()
                                .find(|r| r.agent.id == id)
                            {
                                *existing = row.clone();
                            } else {
                                self.agent_updates.rows.push(row.clone());
                            }
                            if let Some(inspection) = inspection {
                                self.agent_setup.inspections.insert(id.clone(), inspection);
                            }
                            self.agent_updates.recent = Some(row);
                        }
                        Err(error) => {
                            self.agent_updates.errors.insert(id, error);
                        }
                    }
                }
            }
            cx.notify();
        }
        for row in &self.agent_updates.rows {
            for prefix in ["update", "error"] {
                self.agent_updates
                    .focus
                    .entry(format!("{prefix}:{}", row.agent.id))
                    .or_insert_with(|| cx.focus_handle());
            }
        }
        if !self.agent_updates.loaded && !self.agent_updates.loading {
            self.agent_updates.loading = true;
            let (root, config, agents, tx, generation) = (
                self.root.clone(),
                self.config.clone(),
                self.agents.clone(),
                self.agent_updates.tx.clone(),
                self.agent_updates.generation,
            );
            std::thread::spawn(move || {
                let rows = agents
                    .into_iter()
                    .filter_map(|agent| {
                        let entry = entry(&root, &config, &agent)?;
                        let state = agent_updates::read(&root, &entry);
                        Some(UpdateRow { agent, state })
                    })
                    .collect();
                let _ = tx.send(Response::Catalog { generation, rows });
            });
        }
    }
    fn available_agent_updates(&self) -> Vec<&UpdateRow> {
        self.agent_updates
            .rows
            .iter()
            .filter(|r| r.state.update_available)
            .collect()
    }
    fn agent_update_keys(&self) -> Vec<String> {
        let mut keys = vec![];
        for row in self.available_agent_updates() {
            let id = &row.agent.id;
            if self.agent_updates.errors.contains_key(id) {
                keys.push(format!("error:{id}"));
            }
            if !self.agent_updates.active.contains(id) {
                keys.push(format!("update:{id}"));
            }
        }
        keys
    }
    fn set_agent_updates_open(
        &mut self,
        open: bool,
        restore: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.agent_updates.open = open;
        if open {
            if let Some(focus) = self
                .agent_update_keys()
                .first()
                .and_then(|key| self.agent_updates.focus.get(key))
            {
                w.focus(focus);
            } else {
                w.focus(&self.agent_updates.popup);
            }
        } else {
            if self.agent_updates.active.is_empty() {
                self.agent_updates.recent = None;
            }
            if restore {
                w.focus(&self.agent_updates.trigger);
            }
        }
        cx.notify();
    }
    fn start_agent_upgrade(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.agent_updates.active.contains(id) {
            return;
        }
        let Some(row) = self
            .agent_updates
            .rows
            .iter()
            .find(|r| r.agent.id == id)
            .cloned()
        else {
            return;
        };
        // The update button is replaced by a noninteractive status while pending.
        // Keep the popover in the focus path so Escape still works after it disappears.
        w.focus(&self.agent_updates.popup);
        self.agent_updates.active.insert(id.into());
        self.agent_updates.errors.remove(id);
        self.agent_updates.expanded.remove(id);
        let (root, config, cwd, tx) = (
            self.root.clone(),
            self.config.clone(),
            self.cwd.clone(),
            self.agent_updates.tx.clone(),
        );
        let id = id.to_owned();
        std::thread::spawn(move || {
            let begin = Instant::now();
            let service = SetupService::new(root.clone());
            let result = (|| -> anyhow::Result<(UpdateRow, Option<Inspection>)> {
                service.upgrade(&id)?;
                let agent = discover_agents(&root, &config)
                    .into_iter()
                    .find(|a| a.id == id)
                    .unwrap_or_else(|| row.agent.clone());
                let state = entry(&root, &config, &agent)
                    .map(|entry| agent_updates::read(&root, &entry))
                    .unwrap_or(InstallState {
                        installed: true,
                        installed_version: row.state.latest_version.clone(),
                        latest_version: row.state.latest_version.clone(),
                        update_available: false,
                    });
                let inspection = service.inspect(&agent, &cwd).ok();
                Ok((UpdateRow { agent, state }, inspection))
            })();
            if result.is_ok() {
                if let Some(remaining) = Duration::from_millis(480).checked_sub(begin.elapsed()) {
                    std::thread::sleep(remaining);
                }
            }
            let _ = tx.send(Response::Upgrade {
                id,
                result: result.map_err(|e| format!("{e:#}")),
            });
        });
        cx.notify();
    }
    fn agent_updates_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            self.set_agent_updates_open(false, true, w, cx);
            cx.stop_propagation();
            return;
        }
        let keys = self.agent_update_keys();
        let selected = keys.iter().position(|key| {
            self.agent_updates
                .focus
                .get(key)
                .is_some_and(|focus| focus.is_focused(w))
        });
        if event.keystroke.key == "tab" && !keys.is_empty() {
            let index = match (selected, event.keystroke.modifiers.shift) {
                (Some(0), true) | (None, true) => keys.len() - 1,
                (Some(i), true) => i - 1,
                (Some(i), false) => (i + 1) % keys.len(),
                (None, false) => 0,
            };
            w.focus(&self.agent_updates.focus[&keys[index]]);
            cx.stop_propagation();
            return;
        }
        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
            if let Some(key) = selected.map(|i| keys[i].clone()) {
                if let Some(id) = key.strip_prefix("update:") {
                    self.start_agent_upgrade(id, w, cx);
                } else if let Some(id) = key.strip_prefix("error:") {
                    if !self.agent_updates.expanded.remove(id) {
                        self.agent_updates.expanded.insert(id.into());
                    }
                    cx.notify();
                }
                cx.stop_propagation();
            }
        }
    }
    fn agent_update_label(&self) -> String {
        let count = self.available_agent_updates().len();
        if count == 1 {
            self.tr("1 ACP update available", "有 1 个 ACP 更新可用")
                .to_owned()
        } else if count > 1 {
            if self.zh() {
                format!("有 {count} 个 ACP 更新可用")
            } else {
                format!("{count} ACP updates available")
            }
        } else {
            let name = self
                .agent_updates
                .recent
                .as_ref()
                .map(|r| r.agent.label.as_str())
                .unwrap_or("ACP");
            if self.zh() {
                format!("{name} 已更新")
            } else {
                format!("{name} updated")
            }
        }
    }
    pub(super) fn render_agent_update_control(&self, cx: &Context<Self>) -> AnyElement {
        let count = self.available_agent_updates().len();
        if count == 0 && self.agent_updates.recent.is_none() {
            return div().w(px(0.)).flex_shrink_0().into_any_element();
        }
        let l = self.layout();
        let t = self.theme;
        let label = self.agent_update_label();
        let owner = cx.entity().downgrade();
        let graphic = if !self.agent_updates.active.is_empty() {
            crate::chat_animation::spinner("agent-updates-spinner", t.subtle, l.px(14.))
        } else {
            icon(
                if count > 0 {
                    "agent-brand/circle-arrow-up.svg"
                } else {
                    "check.svg"
                },
                l.px(14.),
            )
            .into_any_element()
        };
        self.named_button("sidebar-agent-update", "", label.clone(), false)
            .track_focus(&self.agent_updates.trigger)
            .relative()
            .h(px(l.sidebar.row_height - l.px(4.)))
            .min_w(px(l.sidebar.row_height - l.px(4.)))
            .px(px(l.px(4.)))
            .gap(px(l.px(4.)))
            .text_color(t.subtle)
            .when(self.agent_updates.open, |d| {
                d.bg(t.control.hover).text_color(t.control.active)
            })
            .child(graphic)
            .when(count > 0, |d| d.child(count.to_string()))
            .tooltip(move |_, cx| {
                cx.new(|cx| {
                    let subscription = owner
                        .upgrade()
                        .map(|parent| cx.observe(&parent, |_, _, cx| cx.notify()));
                    UpdateTooltip {
                        label: label.clone(),
                        theme: t,
                        owner: owner.clone(),
                        _subscription: subscription,
                    }
                })
                .into()
            })
            .on_click(cx.listener(|s, _, w, cx| {
                s.set_agent_updates_open(!s.agent_updates.open, false, w, cx)
            }))
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    s.set_agent_updates_open(!s.agent_updates.open, true, w, cx);
                    cx.stop_propagation();
                }
            }))
            .into_any_element()
    }
    pub(super) fn render_agent_update_popover(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.agent_updates.open {
            return None;
        }
        let l = self.layout();
        let t = self.theme;
        let available = self.available_agent_updates();
        let count = available.len();
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(l.px(12.)))
            .p(px(l.px(12.)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(l.px(14.)))
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.tr("ACP updates", "ACP 更新")),
                    )
                    .when(count > 0, |d| {
                        d.child(
                            div()
                                .h(px(l.px(20.)))
                                .px(px(l.px(6.)))
                                .rounded_md()
                                .bg(t.panel)
                                .text_size(px(l.px(10.)))
                                .child(if self.zh() {
                                    format!("{count} 个")
                                } else {
                                    format!("{count} ready")
                                }),
                        )
                    }),
            )
            .child(
                div()
                    .text_size(px(l.px(12.)))
                    .line_height(px(l.px(16.)))
                    .text_color(t.muted)
                    .child(self.tr(
                        "Install managed ACP runtime updates.",
                        "安装托管的 ACP 运行时更新。",
                    )),
            );
        if let Some(recent) = &self.agent_updates.recent {
            let version = recent
                .state
                .installed_version
                .as_deref()
                .or(recent.state.latest_version.as_deref())
                .unwrap_or(self.tr("the latest version", "最新版本"));
            let message = if self.zh() {
                format!("{} 已更新至 {version}", recent.agent.label)
            } else {
                format!("{} updated to {version}", recent.agent.label)
            };
            content = content.child(
                div()
                    .flex()
                    .gap(px(l.px(6.)))
                    .text_size(px(l.px(12.)))
                    .text_color(t.muted)
                    .relative()
                    .child(crate::accessibility::semantic_marker(
                        "agent-update-completed",
                        accesskit::Role::Status,
                        message.clone(),
                    ))
                    .child(icon("check.svg", l.px(14.)).text_color(t.feedback.success))
                    .child(message),
            );
        }
        let mut rows = div()
            .id("agent-update-rows")
            .max_h(px(l.px(300.).min((self.viewport_height - 190.).max(80.))))
            .overflow_y_scroll()
            .track_scroll(&self.agent_updates.scroll)
            .flex()
            .flex_col()
            .gap_1();
        for row in available {
            let id = row.agent.id.clone();
            let updating = self.agent_updates.active.contains(&id);
            let error = self.agent_updates.errors.get(&id);
            let expanded = self.agent_updates.expanded.contains(&id);
            let mut description = div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(px(l.px(12.)))
                        .font_weight(FontWeight::MEDIUM)
                        .child(row.agent.label.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .font_family("monospace")
                        .text_size(px(l.px(10.)))
                        .text_color(t.muted)
                        .child(
                            row.state
                                .installed_version
                                .as_ref()
                                .zip(row.state.latest_version.as_ref())
                                .map(|(old, new)| format!("{old} → {new}"))
                                .unwrap_or_else(|| {
                                    self.tr(
                                        "A newer managed runtime is ready.",
                                        "已有新的托管运行时可用。",
                                    )
                                    .into()
                                }),
                        ),
                );
            if let Some(error) = error {
                let key = format!("error:{id}");
                let target = id.clone();
                description = description.child(
                    div()
                        .id(ElementId::Name(format!("agent-update-error-{id}").into()))
                        .focusable()
                        .tab_stop(true)
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(l.control.radius))
                        .cursor_pointer()
                        .hover(move |d| d.bg(t.danger.opacity(0.1)))
                        .relative()
                        .track_focus(&self.agent_updates.focus[&key])
                        .size(px(l.px(20.)))
                        .min_w(px(l.px(20.)))
                        .p_0()
                        .mt(px(l.px(4.)))
                        .text_color(t.danger)
                        .child(crate::accessibility::disclosure_marker(
                            format!("agent-update-error-disclosure-{id}"),
                            self.tr("Error details", "错误详情"),
                            expanded,
                        ))
                        .child(icon("agent-brand/triangle-alert.svg", l.px(14.)))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if !s.agent_updates.expanded.remove(&target) {
                                s.agent_updates.expanded.insert(target.clone());
                            }
                            cx.notify();
                        })),
                );
                if expanded {
                    let message=match agent_updates::error_kind(error){"disk"=>self.tr("Not enough disk space. Free up space, then retry.","磁盘空间不足。释放空间后再重试。"),"npm"=>self.tr("The installer runtime is missing. Update Backchat, then retry.","缺少安装运行时。请更新 Backchat 后重试。"),"timeout"=>self.tr("The install took too long and was stopped. Check your connection, then retry.","安装耗时过长，已停止。请检查网络后重试。"),_=>self.tr("Update failed. Please try again.","更新失败，请重试。")};
                    description = description.child(
                        div()
                            .mt(px(l.px(6.)))
                            .p(px(l.px(8.)))
                            .border_1()
                            .border_color(t.danger.opacity(0.2))
                            .bg(t.danger.opacity(0.05))
                            .rounded_md()
                            .text_size(px(l.px(10.)))
                            .line_height(px(l.px(16.)))
                            .text_color(t.danger)
                            .child(message)
                            .child(
                                div()
                                    .id(ElementId::Name(
                                        format!("agent-update-error-body-{id}").into(),
                                    ))
                                    .mt(px(l.px(6.)))
                                    .max_h(px(l.px(112.)))
                                    .overflow_y_scroll()
                                    .font_family("monospace")
                                    .text_color(t.muted)
                                    .child(error.clone()),
                            ),
                    );
                }
            }
            let action = if updating {
                let label = if self.zh() {
                    format!("正在更新 {}", row.agent.label)
                } else {
                    format!("Updating {}", row.agent.label)
                };
                div()
                    .w(px(l.px(80.)))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .text_size(px(l.px(10.)))
                    .line_height(px(l.px(12.)))
                    .text_color(t.muted)
                    .relative()
                    .child(crate::accessibility::semantic_marker(
                        format!("agent-update-status-{id}"),
                        accesskit::Role::Status,
                        label,
                    ))
                    .child(crate::chat_animation::spinner(
                        format!("agent-update-spin-{id}"),
                        t.muted,
                        l.px(12.),
                    ))
                    .child(self.tr("Updating…", "正在更新…"))
                    .into_any_element()
            } else {
                let target = id.clone();
                let label = if error.is_some() {
                    self.tr("Retry", "重试")
                } else {
                    self.tr("Update", "更新")
                };
                let accessible = if self.zh() {
                    format!(
                        "{} {}",
                        if error.is_some() {
                            "重试更新"
                        } else {
                            "更新"
                        },
                        row.agent.label
                    )
                } else {
                    if error.is_some() {
                        format!("Retry {} update", row.agent.label)
                    } else {
                        format!("Update {}", row.agent.label)
                    }
                };
                self.named_button(format!("agent-update-start-{id}"), label, accessible, false)
                    .relative()
                    .track_focus(&self.agent_updates.focus[&format!("update:{id}")])
                    .h(px(l.px(24.)))
                    .min_w(px(l.px(40.)))
                    .text_size(px(l.px(10.)))
                    .border_1()
                    .border_color(t.border)
                    .on_click(cx.listener(move |s, _, w, cx| s.start_agent_upgrade(&target, w, cx)))
                    .into_any_element()
            };
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(l.px(8.)))
                    .p(px(l.px(6.)))
                    .rounded_md()
                    .hover(move |d| d.bg(t.panel.opacity(0.5)))
                    .child(
                        div()
                            .size(px(l.px(24.)))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(self.agent_update_icon(&row.agent, l.px(14.))),
                    )
                    .child(description)
                    .child(action),
            );
        }
        content = content.child(rows).child(
            div()
                .flex()
                .items_start()
                .gap(px(l.px(6.)))
                .text_size(px(l.px(11.)))
                .line_height(px(l.px(16.)))
                .text_color(t.muted)
                .child(icon("info.svg", l.px(12.)).mt(px(l.px(2.))))
                .child(div().flex_1().min_w_0().child(self.tr(
                    "Running tasks use the new version after restart.",
                    "正在运行的任务将在重启后使用新版本。",
                ))),
        );
        Some(
            div()
                .id("agent-updates-popover")
                .absolute()
                .left(px((l.shell.sidebar_footprint - l.px(40.))
                    .max(8.)
                    .min((self.viewport_width - l.px(272.) - 8.).max(8.))))
                .bottom(px(l.shell.stage_inset + l.sidebar.row_height + l.px(8.)))
                .w(px(l.px(272.).min((self.viewport_width - 16.).max(160.))))
                .max_h(px((self.viewport_height - 64.).max(100.)))
                .rounded(px(l.control.radius))
                .border_1()
                .border_color(t.border)
                .bg(t.bg)
                .shadow_lg()
                .occlude()
                .track_focus(&self.agent_updates.popup)
                .on_mouse_down_out(
                    cx.listener(|s, _, w, cx| s.set_agent_updates_open(false, false, w, cx)),
                )
                .on_key_down(cx.listener(Self::agent_updates_key))
                .on_action(cx.listener(|s, _: &crate::ClosePopup, w, cx| {
                    s.set_agent_updates_open(false, true, w, cx);
                    cx.stop_propagation();
                }))
                .child(content)
                .into_any_element(),
        )
    }
    fn agent_update_icon(&self, agent: &AgentInfo, size: f32) -> AnyElement {
        if let Some(path) = crate::assets::agent_brand_path(&agent.id) {
            return icon(path, size)
                .text_color(self.theme.muted)
                .into_any_element();
        }
        if let Some(url) = &agent.icon {
            let resource = Resource::Uri(SharedUri::from(url.clone()));
            let tint = Rgba::from(self.theme.muted);
            let key_color = u32::from(tint);
            let masks = self.agent_updates.icon_masks.clone();
            return img(move |window: &mut Window, cx: &mut App| {
                let loaded = window.use_asset::<ImageAssetLoader>(&resource, cx)?;
                Some(loaded.map(|source| {
                    let mut masks = masks.lock().unwrap();
                    masks
                        .entry((source.id, key_color))
                        .or_insert_with(|| Arc::new(tint_agent_mask(&source, tint)))
                        .clone()
                }))
            })
            .size(px(size))
            .object_fit(ObjectFit::Contain)
            .into_any_element();
        }
        icon("bot.svg", size)
            .text_color(self.theme.muted)
            .into_any_element()
    }
}

struct UpdateTooltip {
    owner: WeakEntity<Backchat>,
    _subscription: Option<Subscription>,
    label: String,
    theme: Theme,
}
impl Render for UpdateTooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(owner) = self.owner.upgrade() {
            let owner = owner.read(cx);
            self.label = owner.agent_update_label();
            self.theme = owner.theme;
        }
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(self.theme.panel)
            .border_1()
            .border_color(self.theme.border)
            .text_color(self.theme.fg)
            .text_size(px(12.))
            .child(self.label.clone())
    }
}
impl Backchat {
    pub(crate) fn agent_update_snapshot(&self) -> Value {
        json!({"open":self.agent_updates.open,"loaded":self.agent_updates.loaded,"active":self.agent_updates.active,"errors":self.agent_updates.errors,"expanded":self.agent_updates.expanded,"recent":self.agent_updates.recent.as_ref().map(|r|json!({"id":r.agent.id,"label":r.agent.label,"state":r.state})),"rows":self.agent_updates.rows.iter().filter(|r|r.state.installed).map(|r|json!({"id":r.agent.id,"label":r.agent.label,"state":r.state})).collect::<Vec<_>>()})
    }
}

// CSS mask-image uses the source alpha channel, irrespective of source RGB.
fn tint_agent_mask(source: &RenderImage, tint: Rgba) -> RenderImage {
    let frames = (0..source.frame_count())
        .map(|index| {
            let dimensions = source.size(index);
            let mut bytes = source.as_bytes(index).unwrap_or_default().to_vec();
            for pixel in bytes.chunks_exact_mut(4) {
                pixel[0] = (tint.b * 255.).round() as u8;
                pixel[1] = (tint.g * 255.).round() as u8;
                pixel[2] = (tint.r * 255.).round() as u8;
                pixel[3] = (pixel[3] as f32 * tint.a).round() as u8;
            }
            image::Frame::from_parts(
                image::RgbaImage::from_raw(
                    dimensions.width.0 as u32,
                    dimensions.height.0 as u32,
                    bytes,
                )
                .expect("GPUI image has complete pixel data"),
                0,
                0,
                source.delay(index),
            )
        })
        .collect::<Vec<_>>();
    RenderImage::new(frames)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn registry_icon_is_alpha_mask_not_original_color() {
        let image = RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 128]).unwrap(),
        )]);
        let masked = tint_agent_mask(
            &image,
            Rgba {
                r: 0.2,
                g: 0.4,
                b: 0.6,
                a: 0.5,
            },
        );
        assert_eq!(
            masked.as_bytes(0).unwrap(),
            [153, 102, 51, 128, 153, 102, 51, 64]
        );
    }
}
