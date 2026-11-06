//! Original response selection toolbar and annotation markers, over native text layouts.
use super::*;
impl Backchat {
    pub(super) fn response_scope(
        &self,
        session: &str,
        turn: &str,
        surface: String,
        cx: &Context<Self>,
    ) -> crate::selection::Scope {
        let weak = cx.entity().downgrade();
        crate::selection::Scope {
            text_system: cx.text_system().clone(),
            state: self.transcript_ui.selection.clone(),
            session: session.into(),
            turn: turn.into(),
            surface,
            separator: "",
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
        let active = state.anchor.is_some();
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
    fn annotate_response(&mut self, side: bool, w: &mut Window, cx: &mut Context<Self>) {
        let selected = self.transcript_ui.selection.borrow().selected();
        let Some(selected) = selected else { return };
        let id = Uuid::new_v4().to_string();
        let annotation = json!({"id":id,"source_session_id":selected.session,"source_turn_id":selected.turn,"text":selected.text});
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
        let mut layer = div().absolute().inset_0();
        if !state.dragging {
            if let Some(selected) = state.selected() {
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
                let Some(selected) = state.marker(&id) else {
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
        json!({"dragging":state.dragging,"selection":state.selected().map(|s|json!({"text":s.text,"session":s.session,"turn":s.turn,"rect":{"x":f32::from(s.rect.left()),"y":f32::from(s.rect.top()),"width":f32::from(s.rect.size.width),"height":f32::from(s.rect.size.height)}})),"annotations":self.prompt_annotations(&self.active)})
    }
}
