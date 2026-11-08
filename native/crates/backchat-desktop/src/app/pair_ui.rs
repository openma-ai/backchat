//! PairChatView.tsx: ordinary sessions, distinct turn IDs, one shared composer.
//! The source removed its standalone launcher; existing pairs remain reachable.
use super::*;
use backchat_core::storage::PersistedPairGroup;
#[derive(Default)]
pub(super) struct PairUi {
    pub groups: Vec<PersistedPairGroup>,
    pending: HashMap<String, Pending>,
    pub(super) scroll: HashMap<String, ScrollHandle>,
    last_refresh: i64,
    _manager: Option<backchat_core::pair::PairManager>,
}
struct Pending {
    text: String,
    attachments: Vec<Value>,
    references: Vec<Value>,
}
impl PairUi {
    pub fn new(
        root: &std::path::Path,
        store: Option<&SessionStore>,
        runtime: Option<&Runtime>,
    ) -> Self {
        let manager =
            runtime.and_then(|r| backchat_core::pair::PairManager::shared(root, r.sender()).ok());
        Self {
            _manager: manager,
            groups: store
                .and_then(|s| s.list_pair_groups().ok())
                .unwrap_or_default(),
            ..Default::default()
        }
    }
}
impl Backchat {
    pub(super) fn is_pair(&self) -> bool {
        self.pair_ui.groups.iter().any(|p| p.pair.id == self.active)
    }
    pub(super) fn pair_member(&self, id: &str) -> bool {
        self.pair_ui
            .groups
            .iter()
            .any(|p| p.members.iter().any(|m| m.id == id))
    }
    pub(super) fn pair_locked(&self, id: &str) -> bool {
        self.pair_ui.pending.contains_key(id)
            || self
                .pair_ui
                .groups
                .iter()
                .find(|p| p.pair.id == id)
                .is_some_and(|p| {
                    p.members.iter().any(|m| {
                        self.chats
                            .get(&m.id)
                            .is_some_and(|c| c.running || c.starting)
                    })
                })
    }
    pub(super) fn open_pair(&mut self, id: String, w: &mut Window, cx: &mut Context<Self>) {
        let Some(pair) = self
            .pair_ui
            .groups
            .iter()
            .find(|p| p.pair.id == id)
            .cloned()
        else {
            return;
        };
        self.detach_openma();
        self.history_leave();
        self.active = id;
        self.page = Page::Chat;
        self.popup = None;
        self.attachments.clear();
        self.project = None;
        for member in pair.members {
            self.pair_ui.scroll.entry(member.id.clone()).or_default();
            self.open_history_window(&member.id,cx);
            if !member.acp_session_id.is_empty() {
                self.start_pair_member(&member, cx);
            } else {
                self.command(Command::Snapshot {
                    local_id: member.id,
                });
            }
        }
        self.input.update(cx, |i, cx| {
            i.set_text(
                self.drafts.get(&self.active).cloned().unwrap_or_default(),
                cx,
            )
        });
        w.focus(&self.input.read(cx).focus);
        cx.notify();
    }
    fn start_pair_member(&mut self, member: &PersistedSession, cx: &mut Context<Self>) -> bool {
        if self
            .chats
            .get(&member.id)
            .is_some_and(|c| c.ready || c.starting)
        {
            return true;
        }
        let Some(agent) = self
            .agents
            .iter()
            .find(|a| a.id == member.agent_id && a.installed)
            .cloned()
        else {
            self.chats.entry(member.id.clone()).or_default().error =
                Some(format!("Agent {} is not installed.", member.agent_id));
            cx.notify();
            return false;
        };
        let cwd = if member.cwd.is_empty() {
            self.root.join("sessions").join(&member.id)
        } else {
            PathBuf::from(&member.cwd)
        };
        if let Err(error) = std::fs::create_dir_all(&cwd) {
            self.chats.entry(member.id.clone()).or_default().error = Some(error.to_string());
            cx.notify();
            return false;
        }
        self.chats.entry(member.id.clone()).or_default().starting = true;
        self.command(Command::StartConfigured {
            start: StartSession {
                local_id: member.id.clone(),
                agent: AgentCommand {
                    program: agent.command,
                    args: agent.args,
                    env: agent.env.into_iter().collect(),
                },
                cwd,
                acp_session_id: (!member.acp_session_id.is_empty())
                    .then_some(member.acp_session_id.clone()),
                mcp_servers: self.config["mcp_servers"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            },
            options: self.session_options(&member.id, &member.agent_id),
        });
        true
    }
    pub(super) fn send_pair(&mut self, cx: &mut Context<Self>) {
        if self.pair_locked(&self.active) {
            return;
        }
        let Some(pair) = self
            .pair_ui
            .groups
            .iter()
            .find(|p| p.pair.id == self.active)
            .cloned()
        else {
            return;
        };
        if pair.members.is_empty() {
            return;
        }
        let text = self.input.read(cx).text();
        let mut attachments = vec![];
        for path in &self.attachments {
            match backchat_core::local_files::attachment(path) {
                Ok(Some(value)) => attachments.push(value),
                Ok(None) => {}
                Err(error) => {
                    self.notice = Some(format!("Could not attach file: {error:#}"));
                    cx.notify();
                    return;
                }
            }
        }
        let references = self
            .mentions
            .references
            .get(&self.active)
            .cloned()
            .unwrap_or_default();
        if text.trim().is_empty() && attachments.is_empty() && references.is_empty() {
            return;
        }
        for member in &pair.members {
            if !self.start_pair_member(member, cx) {
                return;
            }
        }
        self.pair_ui.pending.insert(
            pair.pair.id,
            Pending {
                text,
                attachments,
                references,
            },
        );
        cx.notify();
    }
    pub(super) fn poll_pairs(&mut self, cx: &mut Context<Self>) {
        let now = transcript::now();
        if now - self.pair_ui.last_refresh > 1000 {
            self.pair_ui.last_refresh = now;
            if let Some(store) = &self.store {
                if let Ok(groups) = store.list_pair_groups() {
                    let changed = serde_json::to_value(&groups).ok()
                        != serde_json::to_value(&self.pair_ui.groups).ok();
                    self.pair_ui.groups = groups;
                    if changed {
                        cx.notify();
                    }
                }
            }
        }
        let pending = self.pair_ui.pending.keys().cloned().collect::<Vec<_>>();
        for id in pending {
            let Some(group) = self
                .pair_ui
                .groups
                .iter()
                .find(|p| p.pair.id == id)
                .cloned()
            else {
                self.pair_ui.pending.remove(&id);
                continue;
            };
            if group.members.iter().any(|m| {
                self.chats
                    .get(&m.id)
                    .is_some_and(|c| c.error.is_some() && !c.starting)
            }) {
                self.pair_ui.pending.remove(&id);
                cx.notify();
                continue;
            }
            if !group.members.iter().all(|m| {
                self.chats
                    .get(&m.id)
                    .is_some_and(|c| c.ready && !c.starting && !c.configuring)
            }) {
                continue;
            }
            let Some(pending) = self.pair_ui.pending.remove(&id) else {
                continue;
            };
            let display = crate::composer_logic::prompt_display_text(
                &pending.text,
                &pending.attachments,
                0,
                pending.references.len(),
                true,
            );
            let wire = mentions::prompt_context(&pending.text, &pending.references);
            let mut metadata_attachments = pending.attachments.clone();
            for attachment in &mut metadata_attachments {
                if let Some(object) = attachment.as_object_mut() {
                    object.remove("data");
                }
            }
            for member in &group.members {
                let telemetry = backchat_core::telemetry::Telemetry::shared(
                    &self.root,
                    env!("CARGO_PKG_VERSION"),
                );
                let mut action =
                    telemetry.prompt_action(pending.text.encode_utf16().count(), false);
                let turn = Uuid::new_v4().to_string();
                telemetry.link_turn(&member.id, &turn, &action.traceparent());
                let mut blocks = vec![json!({"type":"text","text":wire})];
                let images = self
                    .chats
                    .get(&member.id)
                    .and_then(|c| {
                        c.initialized
                            .pointer("/agentCapabilities/promptCapabilities/image")
                    })
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                blocks.extend(
                    pending
                        .attachments
                        .iter()
                        .map(|a| attachment_block(a, images)),
                );
                let metadata = json!({"text":display,"client_id":turn,"turn_id":turn,"attachments":metadata_attachments,"session_references":pending.references});
                if let Some(runtime) = &self.runtime {
                    if let Err(error) = runtime.remember_prompt(&member.id, &turn, metadata.clone())
                    {
                        action.failed("Error");
                        self.notice = Some(format!("Could not prepare pair prompt: {error:#}"));
                        continue;
                    }
                }
                begin_turn(
                    self.chats.entry(member.id.clone()).or_default(),
                    &turn,
                    &display,
                    metadata,
                );
                self.chats.get_mut(&member.id).unwrap().running = true;
                self.command(Command::Prompt {
                    local_id: member.id.clone(),
                    turn_id: turn,
                    prompt: blocks,
                });
            }
            if let Some(store) = &self.store {
                if let Err(error) = store
                    .set_pair_title_if_empty(&id, &crate::composer_logic::chat_label(&display, ""))
                {
                    self.notice = Some(error.to_string())
                }
                let _ = store.touch_pair_session(&id);
            }
            self.drafts.remove(&id);
            self.save_drafts();
            self.mentions.references.remove(&id);
            if self.active == id {
                self.attachments.clear();
                self.input.update(cx, |i, cx| i.set_text("", cx));
            }
            cx.notify();
        }
    }
    pub(super) fn cancel_pair(&mut self) {
        if let Some(pair) = self
            .pair_ui
            .groups
            .iter()
            .find(|p| p.pair.id == self.active)
            .cloned()
        {
            self.pair_ui.pending.remove(&self.active);
            for member in pair.members {
                if self.chats.get(&member.id).is_some_and(|c| c.running) {
                    self.command(Command::Cancel {
                        local_id: member.id,
                    });
                }
            }
        }
    }
    pub(super) fn render_pair(&self, cx: &Context<Self>) -> Div {
        let l = self.layout();
        let t = self.theme;
        let Some(pair) = self
            .pair_ui
            .groups
            .iter()
            .find(|p| p.pair.id == self.active)
        else {
            return div().child("Pair not found.");
        };
        let count = pair.members.len();
        let columns = if count <= 4 { 2 } else { 3 };
        let rows = count.div_ceil(columns).max(1);
        let mut grid = div().flex_1().min_h_0().flex().flex_col();
        for (row_index, members) in pair.members.chunks(columns).enumerate() {
            let mut row = div().flex().flex_1().min_h_0();
            for (column, member) in members.iter().enumerate() {
                let mut pane = div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .when(column > 0 || row_index > 0, |d| {
                        d.border_l_1().border_color(t.border.opacity(0.6))
                    });
                let label = self
                    .agents
                    .iter()
                    .find(|a| a.id == member.agent_id)
                    .map(|a| a.label.as_str())
                    .unwrap_or(&member.agent_id);
                pane = pane.child(
                    div()
                        .h(px(l.shell.chat_header_height))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .text_size(px(l.type_scale.ui))
                        .text_color(t.muted)
                        .child(icon("bot.svg", 14.))
                        .child(label.to_string()),
                );
                let wheel_id=member.id.clone();
                let key_id=member.id.clone();
                let mut scroll = div()
                    .id(ElementId::Name(format!("pair-column-{}", member.id).into()))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .on_scroll_wheel(cx.listener(move |s,_:&ScrollWheelEvent,_,cx|s.auxiliary_history_user_scroll(&wheel_id,cx)))
                    .on_key_down(cx.listener(move |s,e:&KeyDownEvent,_,cx| {
                        if matches!(e.keystroke.key.as_str(),"up"|"down"|"pageup"|"pagedown"|"home"|"end"|"space") { s.auxiliary_history_user_scroll(&key_id,cx); }
                    }))
                    .py_6();
                if let Some(handle) = self.pair_ui.scroll.get(&member.id) {
                    scroll = scroll.track_scroll(handle);
                }
                if let Some(chat) = self.chats.get(&member.id) {
                    if self.history_ui.pages.get(&member.id).is_some_and(|p|p.initial && p.loading) && chat.messages.is_empty() {
                        scroll=scroll.child(div().min_h(px(120.)).flex().items_center().justify_center()
                            .child(crate::startup_loader::render(format!("pair-history-startup-{}",member.id),t,true)));
                    } else if chat.messages.is_empty() {
                        scroll = scroll.child(
                            div()
                                .min_h(px(160.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(12.))
                                .text_color(t.subtle)
                                .child(if chat.starting {
                                    self.tr("Loading conversation…", "正在加载对话…")
                                } else {
                                    self.tr("No messages yet", "尚无消息")
                                }),
                        );
                    } else {
                        scroll = scroll.child(self.render_transcript_for(&member.id, chat, cx));
                    }
                    if let Some(error) = &chat.error {
                        scroll =
                            scroll.child(div().p_4().text_color(t.danger).child(error.clone()));
                    }
                    let mut viewport=div().relative().flex_1().min_h_0().flex().flex_col().child(scroll);
                    if let Some(status)=self.render_history_status_for(&member.id,cx) { viewport=viewport.child(status); }
                    if let Some(button)=self.render_auxiliary_scroll_button(&member.id,cx) { viewport=viewport.child(button); }
                    if let Some((id, method, params)) = chat.requests.first() {
                        pane = pane.child(viewport).child(self.request_panel_for(
                            &member.id,
                            id.clone(),
                            method,
                            params,
                            cx,
                        ));
                    } else {
                        pane = pane.child(viewport);
                    }
                } else {
                    pane = pane.child(
                        scroll.child(self.tr("Starting pair members…", "正在启动多个智能体…")),
                    );
                }
                row = row.child(pane);
            }
            if members.len() < columns {
                for _ in members.len()..columns {
                    row = row.child(div().flex_1());
                }
            }
            grid = grid.child(row);
        }
        let _ = rows;
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(grid)
            .child(self.render_pair_composer(cx))
    }
    fn render_pair_composer(&self, cx: &Context<Self>) -> Div {
        let l = self.layout();
        let locked = self.pair_locked(&self.active);
        let count = self
            .pair_ui
            .groups
            .iter()
            .find(|p| p.pair.id == self.active)
            .map(|p| p.members.len())
            .unwrap_or(0);
        let content = !self.input.read(cx).text().trim().is_empty()
            || !self.attachments.is_empty()
            || self
                .mentions
                .references
                .get(&self.active)
                .is_some_and(|r| !r.is_empty());
        let mut body = div()
            .rounded(px(l.composer.radius))
            .border_1()
            .border_color(self.theme.border)
            .bg(self.theme.panel)
            .px(px(l.composer.padding_inline))
            .py(px(l.composer.padding_block));
        if self
            .mentions
            .references
            .get(&self.active)
            .is_some_and(|r| !r.is_empty())
        {
            body = body.child(self.render_references(cx));
        }
        body = body.child(
            div()
                .px(px(l.composer.body_inline))
                .pt(px(l.composer.body_offset))
                .child(self.input.clone()),
        );
        for (index, path) in self.attachments.iter().enumerate() {
            body = body.child(
                self.button(
                    format!("pair-attachment-{index}"),
                    format!(
                        "{} ×",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    ),
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.attachments.remove(index);
                    cx.notify()
                })),
            );
        }
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .mt(px(l.composer.section_gap))
                .h(px(l.control.height))
                .child(
                    self.button("pair-attach", "")
                        .child(icon("plus.svg", 14.))
                        .on_click(cx.listener(|s, _, _, cx| s.attach(cx))),
                )
                .child(
                    self.button(
                        "pair-permission",
                        self.permission_policy_label().to_string(),
                    )
                    .child(icon("chevron-down.svg", 14.))
                    .on_click(cx.listener(|s, e: &ClickEvent, w, cx| {
                        s.menu_anchor = Some(e.position());
                        s.popup = Some(Popup::Permissions);
                        w.focus(&s.focus);
                        cx.notify()
                    })),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(icon("participants.svg", 14.))
                        .child(format!("{count} agents")),
                )
                .child(
                    self.button("pair-submit", if locked { "■" } else { "↵" })
                        .when(locked || content, |d| {
                            d.bg(self.theme.fg).text_color(self.theme.bg)
                        })
                        .when(!locked && !content, |d| d.opacity(0.35))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if locked {
                                s.cancel_pair()
                            } else {
                                s.send_pair(cx)
                            }
                            cx.notify()
                        })),
                ),
        );
        div()
            .w_full()
            .max_w(px(l.composer.frame_width))
            .mx_auto()
            .px(px(l.composer.frame_inline))
            .mb(px(l.shell.stage_inset))
            .child(body)
    }
    pub(super) fn render_pair_rows(&self, cx: &Context<Self>) -> Div {
        let l = self.layout();
        let mut out = div().flex().flex_col();
        let pairs = self
            .pair_ui
            .groups
            .iter()
            .filter(|p| p.pair.archived_at.is_none())
            .collect::<Vec<_>>();
        if pairs.is_empty() {
            return out;
        }
        out = out.child(self.sidebar_heading(
            "pairs",
            self.tr("Multi-Agent chats", "多 Agent 对话"),
            "sidebar-pairs-closed",
            None,
            cx,
        ));
        if !self.expanded.contains("sidebar-pairs-closed") {
            for p in pairs {
                let id = p.pair.id.clone();
                let menu = id.clone();
                let title = if p.pair.title.is_empty() {
                    self.tr("Multi-Agent chat", "多 Agent 对话").to_string()
                } else {
                    p.pair.title.clone()
                };
                out = out.child(
                    self.sidebar_grid(format!("pair-{id}"), 0, self.active == id)
                        .mt(px(l.sidebar.row_gap))
                        .child(icon("participants.svg", l.sidebar.icon))
                        .child(div().flex_1().min_w_0().truncate().child(title))
                        .child(
                            self.sidebar_action(format!("pair-menu-{id}"), "more.svg")
                                .opacity(0.)
                                .group_hover("sidebar-row", |d| d.opacity(1.))
                                .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                                    cx.stop_propagation();
                                    s.menu_anchor = Some(e.position());
                                    s.popup = Some(Popup::Session(menu.clone()));
                                    w.focus(&s.focus);
                                    cx.notify()
                                })),
                        )
                        .on_click(cx.listener(move |s, _, w, cx| s.open_pair(id.clone(), w, cx))),
                );
            }
        }
        out.child(div().h(px(l.px(12.))))
    }
    pub(super) fn pair_menu(&self, id: &str, cx: &Context<Self>) -> Option<Div> {
        let pair = self.pair_ui.groups.iter().find(|p| p.pair.id == id)?;
        let rename = id.to_string();
        let title = pair.pair.title.clone();
        let pin = id.to_string();
        let pinned = pair.pair.pinned_at.is_some();
        let archive = id.to_string();
        Some(
            div()
                .child(
                    self.row("pair-rename", self.tr("Rename", "重命名"), false)
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.show_form(Popup::Rename(rename.clone()), title.clone(), w, cx)
                        })),
                )
                .child(
                    self.row(
                        "pair-pin",
                        if pinned {
                            self.tr("Unpin", "取消置顶")
                        } else {
                            self.tr("Pin", "置顶")
                        },
                        false,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(store) = &s.store {
                            let result = if pinned {
                                store.unpin_pair_session(&pin)
                            } else {
                                store.pin_pair_session(&pin, None)
                            };
                            if let Err(error) = result {
                                s.notice = Some(error.to_string())
                            }
                        }
                        s.pair_ui.last_refresh = 0;
                        s.popup = None;
                        cx.notify()
                    })),
                )
                .child(
                    self.row("pair-archive", self.tr("Archive", "归档"), false)
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if let Some(store) = &s.store {
                                if let Err(error) = store.archive_pair_session(&archive) {
                                    s.notice = Some(error.to_string());
                                    return;
                                }
                            }
                            s.pair_ui.last_refresh = 0;
                            if s.active == archive {
                                s.new_chat(w, cx)
                            }
                            s.popup = None;
                            cx.notify()
                        })),
                ),
        )
    }
    pub(super) fn rename_pair(&mut self, id: &str, title: &str, cx: &mut Context<Self>) -> bool {
        let Some(group) = self.pair_ui.groups.iter().find(|p| p.pair.id == id) else {
            return false;
        };
        if title.trim().is_empty() {
            return true;
        }
        if let Some(store) = &self.store {
            if let Err(error) = store.upsert_pair_session(
                id,
                &title.chars().take(500).collect::<String>(),
                &group.pair.workspace_cwd,
            ) {
                self.notice = Some(error.to_string())
            }
        }
        self.pair_ui.last_refresh = 0;
        self.popup = None;
        cx.notify();
        true
    }
    pub(super) fn pair_placeholder(&self) -> Option<String> {
        let p = self
            .pair_ui
            .groups
            .iter()
            .find(|p| p.pair.id == self.active)?;
        Some(if self.pair_locked(&self.active) {
            self.tr("Waiting for every agent…", "等所有 agent 完成…")
                .to_string()
        } else {
            self.translated("pair.sendToAll")
                .replace("{count}", &p.members.len().to_string())
        })
    }
}
