//! Sidebar-local disclosure and custom sections; source Sidebar.tsx keeps these
//! in UI preferences rather than changing project/session ownership.
use super::*;
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CustomSection {
    pub id: String,
    pub name: String,
    pub session_ids: Vec<String>,
}
#[derive(Clone)]
pub(super) enum SectionDialog {
    Menu(Option<String>),
    Edit(Option<String>),
    Delete(String),
    Move(String),
    Copy(String),
}
pub(super) struct SidebarState {
    pub return_focus: bool,
    pub keyboard_focus: Option<String>,
    pub settings_search: Entity<TextInput>,
    pub settings_focus: std::cell::RefCell<HashMap<String, FocusHandle>>,
    pub width: Option<f32>,
    pub drag: Option<(f32, f32)>,
    pub peek: bool,
    pub peek_deadline: Option<(std::time::Instant, bool)>,
    pub custom: Vec<CustomSection>,
    pub dialog: Option<SectionDialog>,
    pub name: Entity<TextInput>,
}
impl SidebarState {
    pub fn new(root: &std::path::Path, cx: &mut Context<Backchat>) -> Self {
        let custom = std::fs::read(root.join("backchat-custom-sidebar-sections.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let name = cx.new(|cx| TextInput::new("Section name", false, cx));
        cx.subscribe(&name, |s, _, event, cx| {
            if matches!(event, InputEvent::Submit { .. }) {
                s.save_custom_section(cx);
            } else if matches!(event, InputEvent::Escape) {
                s.sidebar_state.dialog = None;
            }
            cx.notify()
        })
        .detach();
        let settings_search = cx.new(|cx| TextInput::new("Search settings...", false, cx));
        cx.subscribe(&settings_search, |s, _, event, cx| {
            if matches!(event, InputEvent::Escape) {
                s.settings_back(cx);
            }
            cx.notify();
        })
        .detach();
        Self {
            return_focus: false,
            keyboard_focus: None,
            settings_search,
            settings_focus: Default::default(),
            width: None,
            drag: None,
            peek: false,
            peek_deadline: None,
            custom,
            dialog: None,
            name,
        }
    }
}
impl Backchat {
    pub(super) fn persist_sidebar(&self) {
        let _ = std::fs::write(
            self.root.join("backchat-custom-sidebar-sections.json"),
            serde_json::to_vec(&self.sidebar_state.custom).unwrap_or_default(),
        );
        let _ = std::fs::write(
            self.root.join("backchat-sidebar-disclosures.json"),
            serde_json::to_vec(&self.expanded).unwrap_or_default(),
        );
    }
    pub(super) fn custom_section_for(&self, id: &str) -> Option<&str> {
        self.sidebar_state
            .custom
            .iter()
            .find(|s| s.session_ids.iter().any(|v| v == id))
            .map(|s| s.id.as_str())
    }
    pub(super) fn sidebar_menu(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.sidebar_state.dialog = Some(SectionDialog::Menu(id));
        self.popup = None;
        cx.notify()
    }
    fn edit_custom_section(&mut self, id: Option<String>, w: &mut Window, cx: &mut Context<Self>) {
        let text = id
            .as_ref()
            .and_then(|id| self.sidebar_state.custom.iter().find(|s| &s.id == id))
            .map(|s| s.name.clone())
            .unwrap_or_default();
        self.sidebar_state
            .name
            .update(cx, |i, cx| i.set_text(text, cx));
        self.sidebar_state.dialog = Some(SectionDialog::Edit(id));
        w.focus(&self.sidebar_state.name.read(cx).focus);
        cx.notify()
    }
    fn section_name_valid(&self, cx: &App) -> bool {
        let name = self.sidebar_state.name.read(cx).text();
        let name = name.trim();
        let id = match &self.sidebar_state.dialog {
            Some(SectionDialog::Edit(id)) => id.as_deref(),
            _ => return false,
        };
        !name.is_empty()
            && name.encode_utf16().count() <= 80
            && !self
                .sidebar_state
                .custom
                .iter()
                .any(|s| Some(s.id.as_str()) != id && s.name.to_lowercase() == name.to_lowercase())
    }
    pub(super) fn save_custom_section(&mut self, cx: &mut Context<Self>) {
        if !self.section_name_valid(cx) {
            return;
        }
        let name = self.sidebar_state.name.read(cx).text().trim().to_owned();
        match &self.sidebar_state.dialog {
            Some(SectionDialog::Edit(Some(id))) => {
                if let Some(s) = self.sidebar_state.custom.iter_mut().find(|s| &s.id == id) {
                    s.name = name;
                }
            }
            Some(SectionDialog::Edit(None)) => self.sidebar_state.custom.push(CustomSection {
                id: Uuid::new_v4().to_string(),
                name,
                session_ids: vec![],
            }),
            _ => return,
        }
        self.sidebar_state.dialog = None;
        self.persist_sidebar();
        cx.notify()
    }
    fn move_to_custom_section(
        &mut self,
        session: &str,
        section: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if section.is_some()
            && self
                .sessions
                .iter()
                .any(|r| r.id == session && r.pinned_at.is_some())
        {
            if let Some(store) = &self.store {
                if let Err(e) = store.unpin_session(session) {
                    self.notice = Some(e.to_string());
                    cx.notify();
                    return;
                }
            }
            self.refresh();
        }
        for group in &mut self.sidebar_state.custom {
            group.session_ids.retain(|id| id != session);
            if Some(group.id.as_str()) == section {
                group.session_ids.push(session.into());
            }
        }
        if let Some(id) = section {
            self.expanded.remove(&format!("sidebar-custom-{id}-closed"));
        }
        self.sidebar_state.dialog = None;
        self.persist_sidebar();
        cx.notify()
    }
    pub(super) fn render_custom_sections(&self, cx: &Context<Self>) -> Div {
        let l = self.layout();
        let mut out = div().flex().flex_col();
        let mut pinned = self
            .sessions
            .iter()
            .filter(|s| s.pinned_at.is_some())
            .collect::<Vec<_>>();
        pinned.sort_by_key(|s| std::cmp::Reverse(s.pinned_at));
        if !pinned.is_empty() {
            out = out.child(self.sidebar_heading(
                "pinned",
                self.tr("Pinned", "置顶"),
                "sidebar-pinned-closed",
                None,
                cx,
            ));
            if !self.expanded.contains("sidebar-pinned-closed") {
                for row in pinned {
                    out = out.child(self.session_row_at(row, 0, cx).mt(px(l.sidebar.row_gap)));
                }
            }
            out = out.child(div().h(px(l.px(12.))));
        }
        for section in &self.sidebar_state.custom {
            let key = format!("sidebar-custom-{}-closed", section.id);
            let closed = self.expanded.contains(&key);
            out = out.child(self.sidebar_heading(
                &format!("custom-{}", section.id),
                &section.name,
                &key,
                Some("more.svg"),
                cx,
            ));
            if !closed {
                for row in self
                    .sessions
                    .iter()
                    .filter(|r| r.pinned_at.is_none() && section.session_ids.contains(&r.id))
                {
                    out = out.child(self.session_row_at(row, 0, cx).mt(px(l.sidebar.row_gap)));
                }
            }
            out = out.child(div().h(px(l.px(if closed { 1. } else { 12. }))));
        }
        out
    }
    pub(super) fn render_sidebar_dialog(&self, cx: &Context<Self>) -> AnyElement {
        let Some(dialog) = &self.sidebar_state.dialog else {
            return div().into_any_element();
        };
        let l = self.layout();
        let t = self.theme;
        let mut body = div()
            .w(px(l.px(384.)))
            .max_w(relative(0.95))
            .flex()
            .flex_col()
            .gap(px(l.px(16.)))
            .p(px(l.px(24.)))
            .rounded(px(l.composer.radius))
            .bg(t.surface.raised)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let title = match dialog {
            SectionDialog::Menu(_) => self.tr("Section actions", "分组操作"),
            SectionDialog::Edit(Some(_)) => self.tr("Rename section", "重命名分组"),
            SectionDialog::Edit(None) => self.tr("New section", "新建分组"),
            SectionDialog::Delete(_) => self.tr("Delete section", "删除分组"),
            SectionDialog::Move(_) => self.tr("Move to section", "移至分组"),
            SectionDialog::Copy(_) => self.tr("Copy", "复制"),
        };
        body = body.child(
            div()
                .text_size(px(l.px(18.)))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        );
        match dialog {
            SectionDialog::Menu(id) => {
                let id = id.clone();
                if let Some(section) = id {
                    let rename = section.clone();
                    body = body
                        .child(
                            self.row(
                                "rename-section",
                                self.tr("Rename section", "重命名分组"),
                                false,
                            )
                            .on_click(cx.listener(
                                move |s, _, w, cx| {
                                    s.edit_custom_section(Some(rename.clone()), w, cx)
                                },
                            )),
                        )
                        .child(
                            self.row(
                                "delete-section",
                                self.tr("Delete section", "删除分组"),
                                false,
                            )
                            .text_color(t.danger)
                            .on_click(cx.listener(
                                move |s, _, _, cx| {
                                    s.sidebar_state.dialog =
                                        Some(SectionDialog::Delete(section.clone()));
                                    cx.notify()
                                },
                            )),
                        );
                } else {
                    body = body.child(
                        self.row("new-section", self.tr("New section", "新建分组"), false)
                            .on_click(
                                cx.listener(|s, _, w, cx| s.edit_custom_section(None, w, cx)),
                            ),
                    );
                }
            }
            SectionDialog::Edit(id) => {
                let valid = self.section_name_valid(cx);
                body = body
                    .child(
                        div()
                            .rounded(px(l.control.radius))
                            .bg(t.surface.field)
                            .px(px(l.px(12.)))
                            .py(px(l.px(4.)))
                            .child(self.sidebar_state.name.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(l.px(8.)))
                            .child(
                                self.button("cancel-section", self.tr("Cancel", "取消"))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.sidebar_state.dialog = None;
                                        cx.notify()
                                    })),
                            )
                            .child(
                                self.button(
                                    "save-section",
                                    if id.is_some() {
                                        self.tr("Save", "保存")
                                    } else {
                                        self.tr("Create", "创建")
                                    },
                                )
                                .bg(t.brand)
                                .text_color(t.brand_foreground)
                                .when(!valid, |d| d.opacity(0.5))
                                .on_click(cx.listener(|s, _, _, cx| s.save_custom_section(cx))),
                            ),
                    );
            }
            SectionDialog::Delete(id) => {
                let id = id.clone();
                body=body.child(div().text_size(px(l.type_scale.body)).text_color(t.text.muted).child(self.tr("Chats in this section will return to their usual place in the sidebar.","此分组中的对话会回到侧栏原来的位置。"))).child(div().flex().justify_end().gap(px(l.px(8.))).child(self.button("cancel-delete-section",self.tr("Cancel","取消")).on_click(cx.listener(|s,_,_,cx|{s.sidebar_state.dialog=None;cx.notify()}))).child(self.button("confirm-delete-section",self.tr("Delete section","删除分组")).text_color(t.danger).on_click(cx.listener(move|s,_,_,cx|{s.sidebar_state.custom.retain(|v|v.id!=id);s.sidebar_state.dialog=None;s.persist_sidebar();cx.notify()}))));
            }
            SectionDialog::Move(session) => {
                for group in &self.sidebar_state.custom {
                    let session = session.clone();
                    let id = group.id.clone();
                    let current = self.custom_section_for(&session) == Some(id.as_str());
                    body = body.child(
                        self.row(format!("move-section-{id}"), group.name.clone(), current)
                            .when(current, |d| d.opacity(0.5))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if !current {
                                    s.move_to_custom_section(&session, Some(&id), cx)
                                }
                            })),
                    );
                }
                if self.custom_section_for(session).is_some() {
                    let session = session.clone();
                    body = body.child(
                        self.row(
                            "remove-from-section",
                            self.tr("Remove from section", "移出分组"),
                            false,
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.move_to_custom_section(&session, None, cx)
                        })),
                    );
                }
            }
            SectionDialog::Copy(id) => {
                if let Some(row) = self.sessions.iter().find(|s| &s.id == id) {
                    for (label, text) in [
                        (
                            self.tr("Copy working directory", "复制工作目录"),
                            row.cwd.clone(),
                        ),
                        (self.tr("Copy session ID", "复制会话 ID"), id.clone()),
                    ] {
                        let label = label.to_owned();
                        body = body.child(
                            self.row(format!("copy-{label}"), label, false)
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                                    s.sidebar_state.dialog = None;
                                    cx.notify()
                                })),
                        );
                    }
                }
            }
        }
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x00000060))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.sidebar_state.dialog = None;
                    cx.notify()
                }),
            )
            .child(body)
            .into_any_element()
    }
}

impl Backchat {
    pub(super) fn sidebar_pointer(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let x = f32::from(event.position.x);
        let y = f32::from(event.position.y);
        if let Some((start, width)) = self.sidebar_state.drag {
            self.sidebar_state.width = Some((width + (x - start) / self.zoom).clamp(200., 560.));
            cx.notify();
            return;
        }
        if self.sidebar {
            self.sidebar_state.peek = false;
            self.sidebar_state.peek_deadline = None;
            return;
        }
        let l = self.layout();
        if self.sidebar_state.peek {
            let inside = x <= l.shell.sidebar_footprint + 4. * self.zoom
                && y <= self.viewport_height - l.shell.stage_inset;
            if inside {
                self.sidebar_state.peek_deadline = None;
            } else if self.sidebar_state.peek_deadline.is_none() {
                self.sidebar_state.peek_deadline = Some((
                    std::time::Instant::now() + Duration::from_millis(280),
                    false,
                ));
            }
        } else if x <= 8. * self.zoom && y >= l.shell.header_height {
            if self.sidebar_state.peek_deadline.is_none() {
                self.sidebar_state.peek_deadline =
                    Some((std::time::Instant::now() + Duration::from_millis(120), true));
            }
        } else {
            self.sidebar_state.peek_deadline = None;
        }
    }
    pub(super) fn poll_sidebar(&mut self, cx: &mut Context<Self>) {
        if let Some((deadline, open)) = self.sidebar_state.peek_deadline {
            if std::time::Instant::now() >= deadline {
                if !open && self.popup.is_some() {
                    self.sidebar_state.peek_deadline = Some((
                        std::time::Instant::now() + Duration::from_millis(300),
                        false,
                    ));
                } else {
                    self.sidebar_state.peek = open;
                    self.sidebar_state.peek_deadline = None;
                    cx.notify();
                }
            }
        }
    }
    pub(super) fn render_sidebar_resizer(&self, cx: &Context<Self>) -> AnyElement {
        if !self.sidebar && !self.sidebar_state.peek {
            return div().into_any_element();
        }
        let l = self.layout();
        div()
            .id("sidebar-resizer")
            .absolute()
            .top(px(l.shell.stage_inset))
            .bottom(px(l.shell.stage_inset))
            .left(px(l.shell.sidebar_footprint - 2. * self.zoom))
            .w(px(8. * self.zoom))
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, _, cx| {
                    s.sidebar_state.drag = Some((
                        f32::from(e.position.x),
                        s.layout().shell.sidebar_width / s.zoom,
                    ));
                    s.response_selection_escape();
                    cx.stop_propagation();
                    cx.notify()
                }),
            )
            .into_any_element()
    }
    pub(crate) fn layout_test_snapshot(&self) -> Value {
        let l = self.layout();
        json!({"sidebar":self.sidebar,"peek":self.sidebar_state.peek,"sidebarWidth":l.shell.sidebar_width,"sidebarFootprint":l.shell.sidebar_footprint,"zoom":self.zoom,"dragging":self.sidebar_state.drag.is_some()})
    }
}
