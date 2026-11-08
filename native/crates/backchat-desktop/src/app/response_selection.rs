//! Original response selection toolbar and annotation markers, over native text layouts.
use super::*;
impl Backchat {
    pub(super) fn open_markdown_link_context(
        &mut self,
        action: &crate::selection::OpenLinkContext,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.transcript_ui.selection.borrow_mut().link_context =
            Some(crate::selection::LinkContext {
                url: action.url.clone(),
                label: action.label.clone(),
                position: point(px(action.x), px(action.y)),
                selected: None,
                typed: String::new(),
                last_type: std::time::Instant::now(),
            });
        w.focus(&self.focus);
        cx.notify();
    }
    fn markdown_link_action(&mut self, index: usize, cx: &mut Context<Self>) {
        let menu = self
            .transcript_ui
            .selection
            .borrow_mut()
            .link_context
            .take();
        if let Some(menu) = menu {
            match index {
                0 => self.open_browser_url(&menu.url, cx),
                1 => cx.open_url(&menu.url),
                2 => {
                    cx.write_to_clipboard(ClipboardItem::new_string(menu.url));
                    self.notice = Some(self.tr("Link copied", "链接已复制").into());
                }
                _ => {}
            }
        }
        cx.notify();
    }
    fn markdown_link_menu_labels(&self) -> [String; 3] {
        [
            self.tr("Open in browser", "在当前浏览器打开"),
            self.tr("Open in external browser", "在外部浏览器打开"),
            self.tr("Copy link", "复制链接"),
        ]
        .map(str::to_owned)
    }
    fn markdown_link_menu_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let labels = self.markdown_link_menu_labels();
        let mut state = self.transcript_ui.selection.borrow_mut();
        let Some(menu) = state.link_context.as_mut() else {
            return false;
        };
        let mut activate = None;
        match e.keystroke.key.as_str() {
            "down" => menu.selected = Some(menu.selected.map(|n| (n + 1) % 3).unwrap_or(0)),
            "up" => menu.selected = Some(menu.selected.map(|n| (n + 2) % 3).unwrap_or(2)),
            "home" => menu.selected = Some(0),
            "end" => menu.selected = Some(2),
            "enter" => activate = menu.selected,
            "space" if menu.typed.is_empty() => activate = menu.selected,
            "escape" => state.link_context = None,
            "tab" => {} // Radix context menus retain modal keyboard focus.
            _ if !e.keystroke.modifiers.platform
                && !e.keystroke.modifiers.control
                && !e.keystroke.modifiers.alt =>
            {
                if let Some(ch) = e.keystroke.key_char.as_deref().filter(|s| !s.is_empty()) {
                    if menu.last_type.elapsed() > std::time::Duration::from_secs(1) {
                        menu.typed.clear();
                    }
                    menu.last_type = std::time::Instant::now();
                    menu.typed.push_str(&ch.to_lowercase());
                    let query = if menu
                        .typed
                        .chars()
                        .all(|c| Some(c) == menu.typed.chars().next())
                    {
                        menu.typed.chars().next().unwrap().to_string()
                    } else {
                        menu.typed.clone()
                    };
                    let start = menu
                        .selected
                        .map(|n| n + usize::from(query.chars().count() == 1))
                        .unwrap_or(0);
                    if let Some(index) = (0..3)
                        .map(|n| (start + n) % 3)
                        .find(|n| labels[*n].to_lowercase().starts_with(&query))
                    {
                        menu.selected = Some(index);
                    }
                }
            }
            _ => {}
        }
        drop(state);
        if let Some(index) = activate {
            self.markdown_link_action(index, cx);
        }
        cx.stop_propagation();
        cx.notify();
        true
    }
    fn render_markdown_link_menu(
        &self,
        menu: &crate::selection::LinkContext,
        cx: &Context<Self>,
    ) -> Div {
        let width = 190_f32;
        let height = 127_f32;
        let left =
            (f32::from(menu.position.x) + 2.).min((self.viewport_width - width - 8.).max(8.));
        let top = if f32::from(menu.position.y) + height > self.viewport_height - 8. {
            (f32::from(menu.position.y) - height).max(8.)
        } else {
            f32::from(menu.position.y)
        };
        let mut panel = div()
            .id("markdown-link-menu")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .p(px(4.))
            .flex()
            .flex_col()
            .bg(self.theme.panel)
            .border_1()
            .border_color(self.theme.border)
            .rounded(px(8.))
            .shadow_md()
            .occlude();
        for (index, label) in self.markdown_link_menu_labels().into_iter().enumerate() {
            if index == 2 {
                panel = panel.child(div().h(px(1.)).my(px(4.)).mx(px(-4.)).bg(self.theme.border));
            }
            let weak = cx.entity().downgrade();
            let focused = menu.selected == Some(index);
            let ax_label = label.clone();
            let marker = canvas(
                move |bounds, w, _| {
                    let mut node = accesskit::Node::new(accesskit::Role::MenuItem);
                    node.set_label(ax_label);
                    node.set_bounds(crate::accessibility::rect(bounds));
                    node.add_action(accesskit::Action::Click);
                    node.add_action(accesskit::Action::Focus);
                    let handler: crate::accessibility::Handler =
                        std::rc::Rc::new(move |request, w, cx| {
                            let _ = weak.update(cx, |s, cx| {
                                if request.action == accesskit::Action::Click {
                                    s.markdown_link_action(index, cx);
                                } else if request.action == accesskit::Action::Focus {
                                    if let Some(m) =
                                        s.transcript_ui.selection.borrow_mut().link_context.as_mut()
                                    {
                                        m.selected = Some(index);
                                    }
                                    w.focus(&s.focus);
                                    cx.notify();
                                }
                            });
                        });
                    crate::accessibility::register(
                        format!("markdown-link-menu:{index}"),
                        node,
                        focused,
                        Some(handler),
                        w,
                    );
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0();
            panel = panel.child(
                div()
                    .id(("markdown-link-action", index))
                    .relative()
                    .px(px(8.))
                    .py(px(6.))
                    .min_h(px(24.))
                    .text_size(px(13.))
                    .line_height(px(24.))
                    .rounded(px(8.))
                    .text_color(self.theme.fg)
                    .bg(if menu.selected == Some(index) {
                        self.theme.control.hover
                    } else {
                        transparent_black()
                    })
                    .on_hover(cx.listener(move |s, hovered, _, cx| {
                        if *hovered {
                            if let Some(menu) =
                                s.transcript_ui.selection.borrow_mut().link_context.as_mut()
                            {
                                menu.selected = Some(index);
                            }
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |s, _, _, cx| s.markdown_link_action(index, cx)))
                    .child(label)
                    .child(marker),
            );
        }
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, _, cx| {
                            s.transcript_ui.selection.borrow_mut().link_context = None;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|s, _, _, cx| {
                            s.transcript_ui.selection.borrow_mut().link_context = None;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ),
            )
            .child(panel)
    }

    pub(super) fn response_scope(
        &self,
        session: &str,
        turn: &str,
        surface: String,
        cx: &Context<Self>,
    ) -> crate::selection::Scope {
        let weak = cx.entity().downgrade();
        let link_owner = weak.clone();
        crate::selection::Scope {
            text_system: cx.text_system().clone(),
            state: self.transcript_ui.selection.clone(),
            session: session.into(),
            turn: turn.into(),
            annotation_surface: surface.clone(),
            surface,
            separator: "",
            open_link: std::rc::Rc::new(move |url, _, cx| {
                let _ = link_owner.update(cx, |s, cx| s.open_link(url, cx));
            }),
            changed: std::rc::Rc::new(move |w, cx| {
                weak.update(cx, |s, cx| {
                    w.focus(&s.focus);
                    cx.notify();
                })
                .ok();
            }),
        }
    }
    pub(super) fn response_selection_escape(&mut self) -> bool {
        let mut state = self.transcript_ui.selection.borrow_mut();
        let active = state.anchor.is_some() || state.link_context.is_some();
        state.link_context = None;
        state.clear();
        active
    }
    pub(super) fn response_selection_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self
            .transcript_ui
            .selection
            .borrow_mut()
            .drag_to(e.position)
        {
            cx.notify()
        }
    }
    pub(super) fn response_selection_finish(&mut self, cx: &mut Context<Self>) {
        let mut selection = self.transcript_ui.selection.borrow_mut();
        if selection.dragging {
            selection.dragging = false;
            cx.notify()
        }
    }
    pub(super) fn response_selection_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.markdown_link_menu_key(e, cx) {
            return;
        }
        if e.keystroke.modifiers.shift
            && !e.keystroke.modifiers.platform
            && !e.keystroke.modifiers.control
            && self
                .transcript_ui
                .selection
                .borrow_mut()
                .extend_key(&e.keystroke.key, e.keystroke.modifiers.alt)
        {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if !(e.keystroke.modifiers.platform || e.keystroke.modifiers.control) {
            return;
        }
        if e.keystroke.key == "c" {
            if let Some(selected) = self.transcript_ui.selection.borrow().selected() {
                cx.write_to_clipboard(ClipboardItem::new_string(selected.text));
                cx.stop_propagation();
            }
        } else if e.keystroke.key == "a" && self.transcript_ui.selection.borrow().anchor.is_some() {
            self.transcript_ui.selection.borrow_mut().select_all();
            cx.stop_propagation();
            cx.notify();
        }
    }
    pub(super) fn poll_response_selection(&mut self, cx: &mut Context<Self>) {
        let (session, pointer) = {
            let state = self.transcript_ui.selection.borrow();
            if !state.dragging {
                return;
            }
            let (Some(session), Some(pointer)) = (state.drag_session(), state.pointer) else {
                return;
            };
            (session.to_string(), pointer)
        };
        let Some(scroll) = self.transcript_scroll(&session) else {
            return;
        };
        let bounds = scroll.bounds();
        if bounds.size.height <= px(0.) {
            return;
        }
        let margin = px(28.);
        let delta = if pointer.y < bounds.top() + margin {
            (bounds.top() + margin - pointer.y).min(px(42.)) * 0.4
        } else if pointer.y > bounds.bottom() - margin {
            -(pointer.y - bounds.bottom() + margin).min(px(42.)) * 0.4
        } else {
            return;
        };
        let before = scroll.offset();
        let next = (before.y + delta).clamp(-scroll.max_offset().height, px(0.));
        if next == before.y {
            return;
        }
        scroll.set_offset(point(before.x, next));
        self.follow = false;
        self.transcript_ui.selection.borrow_mut().drag_to(pointer);
        cx.notify();
    }
    fn annotate_response(&mut self, side: bool, w: &mut Window, cx: &mut Context<Self>) {
        let selected = self
            .transcript_ui
            .selection
            .borrow()
            .selected()
            .filter(|s| s.annotatable);
        let Some(selected) = selected else { return };
        let id = Uuid::new_v4().to_string();
        let annotation = json!({"id":id,"source_session_id":selected.session,"source_turn_id":selected.turn,"text":selected.text.trim()});
        self.transcript_ui.selection.borrow_mut().clear();
        if side {
            self.ask_response_in_side(annotation, w, cx);
        } else {
            let destination = if self.is_side_session(&selected.session) {
                selected.session.clone()
            } else {
                self.active.clone()
            };
            self.add_response_annotation(&destination, annotation);
            self.transcript_ui
                .selection
                .borrow_mut()
                .markers
                .insert(id.clone(), (selected.anchor, selected.head));
            self.edit_response_annotation(&destination, &id, selected.rect, w, cx);
        }
        cx.notify();
    }
    pub(super) fn render_response_selection(&self, w: &Window, cx: &Context<Self>) -> Div {
        let state = self.transcript_ui.selection.borrow();
        if let Some(menu) = state.link_context.as_ref() {
            return self.render_markdown_link_menu(menu, cx);
        }
        let mut layer = div().absolute().inset_0();
        if !state.dragging {
            if let Some(selected) = state
                .selected()
                .filter(|selected| selected.visible && selected.annotatable)
            {
                let rect = selected.rect;
                let center = (f32::from(rect.left()) + f32::from(rect.size.width) / 2.)
                    .clamp(192., (self.viewport_width - 192.).max(192.));
                let top = if f32::from(rect.top()) >= 50. {
                    f32::from(rect.top()) - 44.
                } else {
                    f32::from(rect.bottom()) + 8.
                };
                let show_side = selected.session == self.active
                    && !self.selected_agent.is_empty()
                    && !self.is_openma()
                    && !self.is_side_session(&self.active);
                let measure = |text: String| {
                    let mut f = font(".AppleSystemUIFont");
                    f.weight = FontWeight::MEDIUM;
                    let run = TextRun {
                        inline_box: None,
                        font_size: None,
                        len: text.len(),
                        font: f,
                        color: self.theme.fg,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                        letter_spacing: px(0.),
                    };
                    f32::from(
                        w.text_system()
                            .shape_line(text.into(), px(12.), &[run], None)
                            .width,
                    ) + 20.
                };
                let width = measure(self.translated("annotation.addToPrompt"))
                    + if show_side {
                        1. + measure(self.translated("annotation.askInSideChat"))
                    } else {
                        0.
                    };
                let mut toolbar = div()
                    .id("response-selection-toolbar")
                    .absolute()
                    .left(px(center - width / 2.))
                    .top(px(top.clamp(8., (self.viewport_height - 48.).max(8.))))
                    .flex()
                    .items_center()
                    .rounded_md()
                    .bg(self.theme.panel)
                    .border_1()
                    .border_color(self.theme.border)
                    .shadow_md()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        self.button(
                            "response-annotate",
                            self.translated("annotation.addToPrompt"),
                        )
                        .h(px(32.))
                        .px(px(10.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .border_r_1()
                        .border_color(self.theme.border)
                        .on_click(cx.listener(|s, _, w, cx| s.annotate_response(false, w, cx))),
                    );
                if show_side {
                    toolbar = toolbar.child(
                        self.button(
                            "response-side-chat",
                            self.translated("annotation.askInSideChat"),
                        )
                        .h(px(32.))
                        .px(px(10.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .on_click(cx.listener(|s, _, w, cx| s.annotate_response(true, w, cx))),
                    );
                }
                layer = layer.child(toolbar);
            }
        }
        let mut groups = vec![(self.active.clone(), self.prompt_annotations(&self.active))];
        if let Some(owner) = self.visible_side_annotation_owner() {
            groups.push((owner.clone(), self.prompt_annotations(&owner)));
        }
        for (owner, annotations) in groups {
            for (index, annotation) in annotations.into_iter().enumerate() {
                let Some(id) = annotation["id"].as_str().map(str::to_owned) else {
                    continue;
                };
                let Some(selected) = state
                    .marker(&id)
                    .filter(|selected| selected.visible && selected.annotatable)
                else {
                    continue;
                };
                let rect = selected.rect;
                let position = backchat_core::annotations::editor_position(
                    &json!({"left":f32::from(rect.left()),"right":f32::from(rect.right()),"top":f32::from(rect.top()),"bottom":f32::from(rect.bottom()),"width":f32::from(rect.size.width),"height":f32::from(rect.size.height)}),
                    self.viewport_width as f64,
                    self.viewport_height as f64,
                    320.,
                );
                let owner = owner.clone();
                layer = layer.child(
                    self.button(format!("response-marker-{id}"), "")
                        .child(self.annotation_badge((index + 1) as u64))
                        .absolute()
                        .left(px(position["badgeLeft"]
                            .as_f64()
                            .unwrap_or(f32::from(rect.right()) as f64)
                            as f32))
                        .top(px(position["badgeTop"]
                            .as_f64()
                            .unwrap_or(f32::from(rect.top()) as f64)
                            as f32))
                        .size(px(24.))
                        .p_0()
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.transcript_ui.selection.borrow_mut().clear();
                            s.edit_response_annotation(&owner, &id, rect, w, cx)
                        })),
                );
            }
        }
        layer
    }
}

impl Backchat {
    pub(crate) fn response_selection_test_snapshot(&self) -> Value {
        let state = self.transcript_ui.selection.borrow();
        json!({"linkMenu":state.link_context.as_ref().map(|m|json!({"url":m.url,"label":m.label,"x":f32::from(m.position.x),"y":f32::from(m.position.y),"selected":m.selected})),"blocks":state.test_blocks(),"dragging":state.dragging,"selection":state.selected().map(|s|json!({"text":s.text,"session":s.session,"turn":s.turn,"rect":{"x":f32::from(s.rect.left()),"y":f32::from(s.rect.top()),"width":f32::from(s.rect.size.width),"height":f32::from(s.rect.size.height)}})),"annotations":self.prompt_annotations(&self.active)})
    }
}
