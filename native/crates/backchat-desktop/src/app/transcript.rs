//! Native rendering of the original ChatTurn/UserPromptBubble and common 0.11.1
//! AgentUITurnView process boundary. Layout values live in LayoutTokens::transcript.
use super::*;
pub(super) mod layout;
mod protocol_events;
#[derive(Clone, Default)]
pub(super) struct TurnMeta {
    pub started: i64,
    pub ended: Option<i64>,
    pub status: String,
    pub stop_reason: String,
    pub error: Option<String>,
    pub thoughts: backchat_core::thought_timing::ThoughtTiming,
}
pub(super) struct ProcessState { pub session: String, was_streaming: bool, open: bool }
pub(super) struct TranscriptState {
    pub processes: std::cell::RefCell<HashMap<String, ProcessState>>,
    pub protocol_scrolls: std::cell::RefCell<HashMap<String, ScrollHandle>>,
    pub selection_session: String,
    pub selection: std::rc::Rc<std::cell::RefCell<crate::selection::TextSelection>>,
    pub editor: Entity<TextInput>,
    pub editing: Option<String>,
    pub copied: Option<(String, std::time::Instant)>,
    pub clock: i64,
}
impl TranscriptState {
    pub fn new(cx: &mut Context<Backchat>) -> Self {
        let editor = cx.new(|cx| {
            let mut i = TextInput::new("", true, cx);
            i.enter_inserts_newline = true;
            i.min_height = 50.;
            i
        });
        Self {
            processes: Default::default(),
            protocol_scrolls: Default::default(),
            selection_session: String::new(),
            selection: Default::default(),
            editor,
            editing: None,
            copied: None,
            clock: 0,
        }
    }
}
pub(super) fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn elapsed_seconds(meta:&TurnMeta,running:bool,clock:i64)->i64 {
    let end=if running {clock}else{meta.ended.unwrap_or(clock)};
    ((end-meta.started) as f64/1000.).ceil().max(0.) as i64
}
pub(super) fn process_end(items: &[Value]) -> Option<usize> {
    items
        .iter()
        .rposition(|item| item["kind"] != "assistant_text" || item["phase"] == "commentary")
}
pub(super) fn update_meta(chat: &mut Chat, kind: &str, v: &Value, at: i64) {
    super::session_auth::metadata(chat, kind, v);
    let injected=kind=="openma_event"&&v["type"]=="user.message"&&v["data"]["input_kind"]=="steering"&&v["data"]["outcome"]=="injected";
    // I2/I11: injected input is a chronological slice of the authoritative
    // active turn. Its client identity never starts a new parent clock.
    let id = (if injected {v["data"]["active_turn_id"].as_str()}else{None})
        .or(v["turn_id"].as_str())
        .or(v["client_id"].as_str())
        .unwrap_or(&chat.last_turn)
        .to_string();
    if id.is_empty() {
        return;
    }
    let thought_payload = if kind == "agent_thought" {json!({"type":"thought","text":v["text"]})} else {v.clone()};
    let thought = backchat_core::turn::thought_message_id(&thought_payload);
    let (kind, data) = if kind == "openma_event" {
        (v["type"].as_str().unwrap_or(kind), &v["data"])
    } else {
        (kind, v)
    };
    let t = chat.turn_meta.entry(id).or_insert_with(|| TurnMeta {
        started: at,
        status: "pending".into(),
        ..Default::default()
    });
    t.thoughts.observe(thought, at);
    match kind {
        "user_prompt" | "user.message" if !injected => t.started = at,
        "turn_started" | "turn.started" => {
            t.status="running".into();t.ended=None;t.stop_reason.clear();t.error=None;
        },
        "turn_complete" | "turn.completed" | "turn.cancelled" => {
            t.ended = Some(at);
            t.stop_reason = data["stop_reason"]
                .as_str()
                .or(data["stopReason"].as_str())
                .or(data["result"]["stopReason"].as_str())
                .unwrap_or(if kind == "turn.cancelled" {
                    "cancelled"
                } else {
                    ""
                })
                .into();
            t.status = if t.stop_reason == "cancelled" {
                "cancelled"
            } else {
                "complete"
            }
            .into();
        }
        "session_error" | "session.error" => {
            t.ended = Some(at);
            t.status = "error".into();
            t.error = data["error"]["message"]
                .as_str()
                .or(data["message"].as_str())
                .map(str::to_owned);
        }
        _ => {}
    }
}
impl Backchat {
    pub(crate) fn transcript_layout_test_snapshot(&self)->Value{
        let Some(chat)=self.chats.get(&self.active)else{return Value::Null};
        json!({"payloadScrolls":self.transcript_ui.protocol_scrolls.borrow().iter().map(|(key,scroll)|{let b=scroll.bounds();let p=scroll.offset();let m=scroll.max_offset();json!({"key":key,"bounds":{"x":f32::from(b.origin.x),"y":f32::from(b.origin.y),"width":f32::from(b.size.width),"height":f32::from(b.size.height)},"offset":{"x":f32::from(p.x),"y":f32::from(p.y)},"max":{"width":f32::from(m.width),"height":f32::from(m.height)}})}).collect::<Vec<_>>(),"session":self.active,"running":chat.running,"starting":chat.starting,"turns":chat.messages.iter().filter(|m|m.kind=="projection").map(|m|{
            let meta=chat.turn_meta.get(&m.key).cloned().unwrap_or_default();
            let key=format!("process:{}:{}",self.active,m.key);
            let agent=self.sessions.iter().find(|s|s.id==self.active).map(|s|s.agent_id.as_str()).unwrap_or(&self.selected_agent);
            let (visible,has_plan)=protocol_events::activity_snapshot(&m.detail,agent);
            let raw=chat.projectors.get(&m.key).map(|p|p.raw_protocol_events()).unwrap_or(&[]);
            json!({"id":m.key,"status":meta.status,"timeline":visible["timeline"],"sourceTimeline":m.detail["timeline"],"storedTools":m.detail["tools"],"visibleTools":visible["tools"],"rawProtocolEvents":raw,"layout":layout::project(&visible,&meta.status,has_plan||!raw.is_empty(),false),"open":self.transcript_ui.processes.borrow().get(&key).map(|s|s.open)})
        }).collect::<Vec<_>>()})
    }
    pub(super) fn poll_transcript(&mut self, cx: &mut Context<Self>) {
        let now = now() / 1000;
        if self.transcript_ui.clock != now {
            self.transcript_ui.clock = now;
            if self
                .chats
                .values()
                .any(|c| c.running || c.goal["createdAt"].is_number())
            {
                cx.notify()
            }
        }
        if self
            .transcript_ui
            .copied
            .as_ref()
            .is_some_and(|(_, t)| t.elapsed() > Duration::from_millis(1200))
        {
            self.transcript_ui.copied = None;
            cx.notify();
        }
    }
    pub(super) fn render_transcript(&self, chat: &Chat, cx: &Context<Self>) -> Div {
        self.render_transcript_for(&self.active, chat, cx)
    }
    pub(super) fn render_transcript_for(
        &self,
        session: &str,
        chat: &Chat,
        cx: &Context<Self>,
    ) -> Div {
        let l = self.layout();
        let mut body = div()
            .w_full()
            .max_w(px(l.transcript.width))
            .mx_auto()
            .px(px(l.transcript.inset))
            .pt(px(l.transcript.top))
            .pb(px(l.transcript.bottom)+self.disclosure_slack(session))
            .flex()
            .flex_col()
            .gap(px(l.transcript.turn_gap));
        let users: Vec<_> = chat
            .messages
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                (m.kind == "user" || m.kind == "control") && !chat.queued_ids.contains(&m.key)
            })
            .collect();
        self.transcript_ui.selection.borrow_mut().set_turn_order(session, &users.iter().map(|(_, m)| m.key.clone()).collect::<Vec<_>>());
        let scroll = self.transcript_scroll(session);
        let style = self.history_style_key();
        let mut rendered = 0usize;
        let mut skipped = 0usize;
        for (position, (index, user)) in users.iter().enumerate() {
            let projection = chat
                .messages
                .iter()
                .find(|m| m.kind == "projection" && m.key == user.key);
            let meta = chat.turn_meta.get(&user.key).cloned().unwrap_or_default();
            let is_last = position + 1 == users.len();
            let anchor = self
                .search_ui
                .jump
                .as_ref()
                .filter(|j| j.session == session && j.turn == user.key)
                .map(|j| j.anchor.clone());
            let cached_height = scroll.as_ref().and_then(|scroll| {
                let geometry = self.history_ui.geometry.borrow();
                let previous = geometry.turns.get(&(session.into(), user.key.clone()))?;
                let viewport = scroll.bounds();
                let top = previous.bounds.top() + scroll.offset().y - previous.scroll.y;
                let bottom = top + previous.bounds.size.height;
                (anchor.is_none()
                    && (!chat.running || !is_last)
                    && previous.style == style
                    && previous.viewport_width == viewport.size.width
                    && viewport.size.height > px(0.)
                    && (bottom < viewport.top() - px(200.) || top > viewport.bottom() + px(200.)))
                    .then_some(previous.bounds.size.height)
            });
            if let Some(height) = cached_height {
                skipped += 1;
                body = body.child(div().id(("turn-frame", *index)).h(height).flex_shrink_0());
                continue;
            }
            rendered += 1;
            let turn = div()
                .id(("turn-frame", *index))
                .group("transcript-turn")
                .when_some(self.search_turn_highlight(session,&user.key), |d,opacity| {
                    d.rounded(px(10.)).bg(crate::theme::alpha(self.theme.brand,0.08*opacity))
                        .shadow(vec![BoxShadow {color:crate::theme::alpha(self.theme.brand,0.28*opacity),offset:point(px(0.),px(0.)),blur_radius:px(0.),spread_radius:px(1.)}])
                })
                .anchor_scroll(anchor)
                .flex()
                .flex_col()
                .when(user.kind != "control", |d| {
                    d.child(self.render_user_prompt(
                        session,
                        user,
                        &meta,
                        is_last && !chat.running && session == self.active,
                        cx,
                    ))
                })
                .child(self.render_turn_response(
                    session, *index, user, projection, &meta, is_last, chat, cx,
                ));
            body = body.child(turn);
        }
        for (index, message) in chat
            .messages
            .iter()
            .enumerate()
            .filter(|(_, m)| m.kind != "user" && m.kind != "control" && m.kind != "projection")
        {
            body = body.child(self.message(index, message, cx));
        }
        if let Some(scroll) = scroll {
            let geometry = self.history_ui.geometry.clone();
            let session = session.to_string();
            let keys = users.iter().map(|(_, m)| m.key.clone()).collect::<Vec<_>>();
            body = body.on_children_prepainted(move |bounds, _, _| {
                let mut geometry = geometry.borrow_mut();
                geometry.frame += 1;
                let frame = geometry.frame;
                geometry.rendered.insert(session.clone(), rendered);
                geometry.skipped.insert(session.clone(), skipped);
                let viewport_width = scroll.bounds().size.width;
                let offset = scroll.offset();
                for (key, bounds) in keys.iter().zip(bounds) {
                    geometry.turns.insert((session.clone(), key.clone()), history_ui::TurnBounds {
                        bounds, scroll: offset, viewport_width, style, frame,
                    });
                }
            });
        }
        body
    }
    fn turn_action(&self, id: String, glyph: &'static str) -> Stateful<Div> {
        let l = self.layout();
        let t = self.theme;
        div()
            .id(ElementId::Name(id.into()))
            .size(px(l.transcript.action_size))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .text_color(t.text.subtle)
            .cursor_pointer()
            .hover(move |d| d.bg(t.surface.panel).text_color(t.text.primary))
            .child(icon(glyph, l.px(16.)).text_color(t.text.subtle))
    }
    fn copy_action(&self, id: String, text: String, cx: &Context<Self>) -> Stateful<Div> {
        let copied = self
            .transcript_ui
            .copied
            .as_ref()
            .is_some_and(|(key, _)| key == &id);
        self.turn_action(id.clone(), if copied { "check.svg" } else { "copy.svg" })
            .on_click(cx.listener(move |s, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                s.transcript_ui.copied = Some((id.clone(), std::time::Instant::now()));
                cx.notify()
            }))
    }
    fn timestamp(&self, timestamp: i64) -> Div {
        let value = chrono::DateTime::from_timestamp_millis(timestamp)
            .map(|v| {
                v.with_timezone(&chrono::Local)
                    .format("%I:%M %p")
                    .to_string()
            })
            .unwrap_or_default();
        div()
            .text_size(px(self.layout().type_scale.caption))
            .line_height(px(self.layout().type_scale.ui_leading))
            .text_color(self.theme.text.faint)
            .child(value)
    }
    fn render_user_prompt(
        &self,
        session: &str,
        user: &Message,
        meta: &TurnMeta,
        editable: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let l = self.layout();
        let visible_text = crate::composer_logic::visible_prompt_text(&user.text, &user.detail);
        let editing = self.transcript_ui.editing.as_deref() == Some(&user.key);
        let expanded_key = format!("prompt:{}:{}", session, user.key);
        let expanded = self.expanded.contains(&expanded_key);
        let long = visible_text.encode_utf16().count() > 480 || visible_text.lines().count() > 10;
        let mut prompt = div()
            .id(ElementId::Name(format!("prompt-{}", user.key).into()))
            .group("prompt")
            .w_full()
            .max_w(relative(0.95))
            .ml_auto()
            .flex()
            .flex_col()
            .items_end()
            .gap(px(l.transcript.block_gap))
            .mb(px(l.transcript.prompt_gap));
        if let Some(annotations) = user.detail["annotations"]
            .as_array()
            .filter(|a| !a.is_empty())
        {
            prompt = prompt.child(self.render_sent_annotations(annotations, cx));
        }
        if let Some(references) = user.detail["session_references"].as_array() {
            for (index, reference) in references.iter().enumerate() {
                let id = reference["session_id"].as_str().unwrap_or("").to_string();
                let title = reference["title"].as_str().unwrap_or("").to_string();
                prompt = prompt.child(
                    self.button(format!("turn-reference-{}-{index}", user.key), title)
                        .bg(self.theme.panel)
                        .child(icon("chat.svg", 14.).text_color(self.theme.subtle))
                        .on_click(
                            cx.listener(move |s, _, w, cx| s.open_session(id.clone(), w, cx)),
                        ),
                );
            }
        }
        if let Some(attachments) = user.detail["attachments"]
            .as_array()
            .filter(|a| !a.is_empty())
        {
            let mut items = div().flex().flex_wrap().justify_end().gap_2();
            for (i, a) in attachments.iter().enumerate() {
                let file = if let Some(path) = a.as_str() {
                    json!({"path":path,"name":PathBuf::from(path).file_name().unwrap_or_default().to_string_lossy(),"kind":"file"})
                } else {
                    a.clone()
                };
                items = items.child(self.render_attachment(
                    format!("prompt-file-{}-{i}", user.key),
                    file,
                    false,
                    cx,
                ));
            }
            prompt = prompt.child(items);
        }
        let mut bubble = div()
            .max_w_full()
            .min_w_0()
            .rounded(px(l.transcript.prompt_radius))
            .bg(self.theme.panel)
            .px(px(l.transcript.prompt_inset))
            .py(px(l.transcript.prompt_block))
            .text_size(px(l.type_scale.body))
            .line_height(px(l.type_scale.prose_leading));
        if editing {
            bubble = bubble
                .w(px(l.px(420.)))
                .child(
                    div()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(self.theme.border)
                        .bg(self.theme.bg)
                        .child(self.transcript_ui.editor.clone()),
                )
                .child(
                    div()
                        .mt_2()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            self.button("cancel-prompt-edit", self.tr("Cancel", "取消"))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.transcript_ui.editing = None;
                                    cx.notify()
                                })),
                        )
                        .child(
                            self.button("resend-prompt-edit", self.tr("Resend", "重新发送"))
                                .bg(self.theme.fg)
                                .text_color(self.theme.bg)
                                .on_click(cx.listener(|s, _, w, cx| s.submit_prompt_edit(w, cx))),
                        ),
                );
        } else {
            bubble = bubble.child(
                div()
                    .when(long && !expanded, |d| {
                        d.max_h(px(l.px(192.))).overflow_hidden()
                    })
                    .child(crate::markdown::render_prompt(
                        &visible_text,
                        self.theme,
                        Some(&self.cwd),
                    )),
            );
            if long {
                bubble = bubble.child(
                    self.button(
                        format!("expand-prompt-{}", user.key),
                        if expanded {
                            self.tr("Show less", "收起")
                        } else {
                            self.tr("Show more", "展开")
                        },
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !s.expanded.remove(&expanded_key) {
                            s.expanded.insert(expanded_key.clone());
                        }
                        cx.notify()
                    })),
                );
            }
        }
        if !visible_text.is_empty() || editing {
            prompt = prompt.child(bubble);
        }
        if !editing {
            let key = user.key.clone();
            let text = visible_text;
            let mut actions = div()
                .h(px(l.transcript.action_size))
                .flex()
                .items_center()
                .justify_end()
                .gap(px(l.px(4.)))
                .opacity(0.)
                .group_hover("prompt", |d| d.opacity(1.))
                .when(meta.started > 0, |d| d.child(self.timestamp(meta.started)))
                .when(!text.is_empty(), |d| {
                    d.child(self.copy_action(format!("copy-prompt-{key}"), text.clone(), cx))
                });
            if editable {
                actions = actions.child(
                    self.turn_action(format!("edit-prompt-{key}"), "pencil.svg")
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.transcript_ui.editing = Some(key.clone());
                            s.transcript_ui
                                .editor
                                .update(cx, |i, cx| i.set_text(text.clone(), cx));
                            w.focus(&s.transcript_ui.editor.read(cx).focus);
                            cx.notify()
                        })),
                );
            }
            prompt = prompt.child(actions);
        }
        prompt
    }
    pub(super) fn submit_prompt_edit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let text = self.transcript_ui.editor.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        if let Some(id) = self.transcript_ui.editing.take() {
            self.resend_turn(&id, text, w, cx)
        }
    }
    fn resend_turn(&mut self, id: &str, text: String, w: &mut Window, cx: &mut Context<Self>) {
        self.attachments = self
            .chats
            .get(&self.active)
            .and_then(|c| c.messages.iter().find(|m| m.kind == "user" && m.key == id))
            .and_then(|m| m.detail["attachments"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str().or(a["path"].as_str()))
            .map(PathBuf::from)
            .collect();
        self.input.update(cx, |i, cx| i.set_text(text, cx));
        self.send(false, w, cx);
    }
    fn render_turn_response(
        &self,
        session: &str,
        index: usize,
        user: &Message,
        projection: Option<&Message>,
        meta: &TurnMeta,
        last: bool,
        chat: &Chat,
        cx: &Context<Self>,
    ) -> Div {
        let l = self.layout();
        let original_snapshot=projection.map(|m|&m.detail).unwrap_or(&Value::Null);
        let agent_id=self.sessions.iter().find(|s|s.id==session).map(|s|s.agent_id.as_str()).unwrap_or(if session==self.active{&self.selected_agent}else{""});
        let (presentation,has_plan)=protocol_events::activity_snapshot(original_snapshot,agent_id);
        let snapshot=presentation.as_ref();
        let raw_events=chat.projectors.get(&user.key).map(|p|p.raw_protocol_events()).unwrap_or(&[]);
        let timeline = snapshot["timeline"].as_array().cloned().unwrap_or_default();
        let terminal=matches!(meta.status.as_str(),"complete"|"completed"|"error"|"failed"|"cancelled");
        let pending=!terminal&&(meta.status=="pending"||chat.starting&&last);
        let running=!pending&&(meta.status=="running"||(chat.running&&meta.status.is_empty()&&last));
        let effective_status=if pending{"complete"}else if running{"running"}else{meta.status.as_str()};
        let layout=layout::project(snapshot,effective_status,has_plan||!raw_events.is_empty(),pending);
        let key=format!("process:{}:{}",session,user.key);
        let open={
            let mut states=self.transcript_ui.processes.borrow_mut();
            let state=states.entry(key.clone()).or_insert_with(||ProcessState{session:session.into(),was_streaming:running,open:running});
            // ChatTurn explicitly opts into collapseProcessOnComplete. All slices
            // share the same controller, including slices after injected input.
            if state.was_streaming!=running{state.was_streaming=running;state.open=running;}
            state.open
        };
        let elapsed=elapsed_seconds(meta,running,now());
        let mut response=div().flex().flex_col().gap(px(l.transcript.block_gap));
        let mut render_meta=meta.clone();render_meta.status=effective_status.into();
        for (section_index,section) in layout.sections.iter().enumerate(){
            if section.kind=="input"{
                for offset in &section.indices{
                    response=response.child(self.render_process_segment(session,&user.key,index*10000+offset,snapshot,&timeline[*offset],&render_meta,running&&Some(offset)==layout.process.last(),cx));
                }
                continue;
            }
            let mut process=div().flex().flex_col();
            if section_index as i64==layout.process_header_index{
                let header=self.tr(if running{"Working for"}else{"Worked for"},if running{"工作中"}else{"已工作"});
                let label=if self.zh(){format!("{header} {elapsed} 秒")}else{format!("{header} {elapsed}s")};
                let toggle=key.clone();
                process=process.child(div().id(ElementId::Name(format!("process-header-{index}").into()))
                    .focusable().tab_stop(!running)
                    .child({let mut node=accesskit::Node::new(accesskit::Role::Button);node.set_label(label.clone());node.set_expanded(open);if running{node.set_disabled();}crate::accessibility::control_marker(key.clone(),node)})
                    .flex().items_center().gap_2().w_full().pb(px(l.px(4.))).border_b_1().border_color(self.theme.border)
                    .text_size(px(l.type_scale.ui)).line_height(px(l.transcript.process_leading)).font_weight(FontWeight::NORMAL).text_color(self.theme.subtle)
                    .when(!running,|d|d.hover(|d|d.text_color(self.theme.fg))).child(label)
                    .child(crate::chat_animation::process_chevron(format!("{key}-chevron"),key.clone(),open,self.theme))
                    .cursor_pointer().on_click(cx.listener(move|view,_,_,cx|{
                        if running{return}
                        let session=view.transcript_ui.processes.borrow().get(&toggle).map(|s|s.session.clone());
                        if let Some(session)=session{view.begin_disclosure_anchor(&session,&toggle,cx)}
                        if let Some(state)=view.transcript_ui.processes.borrow_mut().get_mut(&toggle){state.open=!state.open;}cx.notify();
                    })));
            }
            let session=session.to_owned();let turn_id=user.key.clone();let snapshot=snapshot.clone();let meta=render_meta.clone();let raw_events=raw_events.to_vec();
            let indices=section.indices.clone();let groups=layout.groups.clone();let supplemental=section_index+1==layout.sections.len();
            process=process.child(self.animated_body(format!("{key}-body-{section_index}"),open,cx,move|view,cx|{
                let has_activity=!indices.is_empty();
                let has_extras=supplemental&&(has_plan||!raw_events.is_empty());
                let mut body=div().flex().flex_col().when(has_activity||has_extras,|d|d.pt(px(l.transcript.block_gap)));
                if has_activity{body=body.child(view.render_activity_sequence(&session,&turn_id,index*10000,&snapshot,&indices,&groups,&meta,cx));}
                if has_extras{
                    let mut extras=div().flex().flex_col().gap(px(l.px(4.))).when(has_activity,|d|d.pt(px(l.transcript.block_gap)));
                    if has_plan{extras=extras.child(view.render_plan_document(&session,index,&snapshot,cx));}
                    if !raw_events.is_empty(){extras=extras.child(view.render_protocol_events(&session,&turn_id,&raw_events,cx));}
                    body=body.child(extras);
                }
                body.into_any_element()
            }).retain_after_open());
            response=response.child(process);
        }
        for part in &layout.answer{
            let segment=&timeline[*part];
            if segment["kind"]=="assistant_text"{
                let scope=self.response_scope(session,&user.key,format!("final-{part}"),cx);
                response=response.child(self.render_stream_markdown(session,&scope,segment["text"].as_str().unwrap_or(""),running&&Some(part)==layout.answer.last(),cx));
            }
        }
        if pending{
            response=response.child(div().h(px(l.transcript.process_leading+l.px(5.))).w_full());
        }
        if pending||layout.show_thinking_fallback&&!layout.thinking_in_process_header{
            let label=if pending{self.translated(if chat.starting{"chat.starting"}else{"chat.sending"})}else{self.translated("chat.thinking")};
            response=response.child(crate::chat_animation::shimmer_status(format!("turn-status-{session}-{}",user.key),label,self.theme,l.type_scale.ui,l.transcript.process_leading));
        }
        if meta.status == "cancelled" && meta.stop_reason != "interrupted" {
            response = response.child(
                div()
                    .text_size(px(l.type_scale.caption))
                    .text_color(self.theme.subtle)
                    .child(self.tr("Cancelled", "已取消")),
            );
        }
        if let Some(error) = meta.error.as_ref() {
            response = response.child(
                div()
                    .text_size(px(l.type_scale.caption))
                    .text_color(self.theme.danger)
                    .child(error.clone()),
            );
        }
        let stop = match meta.stop_reason.as_str() {
            "interrupted" if meta.status == "cancelled" => Some(self.tr(
                "Work was interrupted. Send a new message or retry to continue; previous actions may already have taken effect.",
                "任务已中断。可发送新消息或重试以继续；此前的操作可能已经生效。",
            )),
            "max_tokens" => Some(self.tr("Stopped at the token limit", "已达 token 上限而中止")),
            "max_turn_requests" => Some(self.tr(
                "Stopped at the request limit for one turn",
                "已达单轮请求上限而中止",
            )),
            "refusal" => Some(self.tr("The agent declined to continue", "智能体拒绝继续")),
            _ => None,
        };
        if let Some(stop) = stop {
            response = response.child(
                div()
                    .text_size(px(l.type_scale.caption))
                    .line_height(px(20.))
                    .text_color(if meta.stop_reason == "refusal" {
                        self.theme.muted
                    } else {
                        self.theme.feedback.warning
                    })
                    .child(stop),
            );
        }
        let answer = layout.answer_text.clone();
        let key = user.key.clone();
        let mut footer = div()
            .h(px(l.transcript.action_size))
            .flex()
            .items_center()
            .gap(px(l.px(4.)))
            .when(running || pending || !last, |d| d.opacity(0.))
            .when(!running && !pending && !last, |d| {
                d.group_hover("transcript-turn", |d| d.opacity(1.))
            })
            .when_some(meta.ended, |d, at| d.child(self.timestamp(at)))
            .when(!answer.is_empty(), |d| {
                d.child(self.copy_action(format!("copy-answer-{key}"), answer, cx))
            });
        if session == self.active && last && meta.status == "error" && !chat.running {
            let text = user.text.clone();
            footer = footer.child(
                self.turn_action(format!("retry-{key}"), "rotate-ccw.svg")
                    .on_click(
                        cx.listener(move |s, _, w, cx| s.resend_turn(&key, text.clone(), w, cx)),
                    ),
            );
        }
        if session == self.active && meta.status == "complete" && self.can_fork_turn(&user.key) {
            let key = user.key.clone();
            footer = footer.child(
                self.turn_action(format!("fork-turn-{key}"), "branch.svg")
                    .on_click(cx.listener(move |s, _, w, cx| s.fork_turn(key.clone(), w, cx))),
            );
        }
        response.child(footer)
    }
    fn render_compaction(&self,session:&str,index:usize,compaction:&Value,cx:&Context<Self>)->AnyElement {
        let status=compaction["status"].as_str().unwrap_or("");
        let label=self.translated(match status {"in_progress"=>"chat.compacting","completed"=>"chat.compacted","failed"=>"chat.compactionFailed","cancelled"=>"chat.compactionCancelled",_=>"chat.compaction"});
        let summary=compaction["summary"].as_array().into_iter().flatten().filter(|b|b["type"]=="text").filter_map(|b|b["text"].as_str()).collect::<String>();
        let key=format!("compaction:{session}:{}",compaction["id"].as_str().unwrap_or(""));
        let open=self.expanded.contains(&key);
        let title=if status=="in_progress" {crate::chat_animation::shimmer(format!("{key}-title"),label.clone(),self.theme,13.,24.)} else {div().child(label.clone()).into_any_element()};
        let mut out=div().min_w_0().py(px(4.)).text_size(px(13.)).line_height(px(24.)).text_color(self.theme.muted);
        if !summary.trim().is_empty() {
            let toggle=key.clone();
            out=out.child(div().id(ElementId::Name(key.clone().into())).focusable().tab_stop(true).flex().items_center().gap(px(5.)).cursor_pointer()
                .child(crate::accessibility::disclosure_marker(key.clone(),label,open))
                .child(icon(if open {"details-open.svg"} else {"details-closed.svg"},9.).text_color(self.theme.muted))
                .child(title).on_click(cx.listener(move|s,_,_,cx| {if !s.expanded.remove(&toggle){s.expanded.insert(toggle.clone());}cx.notify();})));
            let session=session.to_owned();
            out=out.child(self.animated_body(format!("{key}-body"),open,cx,move|view,cx| {
                let scope=view.response_scope(&session,"",format!("compaction-{index}"),cx);
                div().pt(px(8.)).min_w_0().child(crate::markdown::render_selectable(&summary,view.theme,None,Some(&scope))).into_any_element()
            }).always_mounted().immediate());
        } else if status=="in_progress" {
            out=out.child(crate::chat_animation::shimmer_status(format!("{key}-status"),label,self.theme,13.,24.));
        } else {out=out.child(title);}
        if let Some(error)=compaction["error"].as_str().filter(|s|!s.is_empty()) {out=out.child(div().mt(px(4.)).text_color(self.theme.danger).child(error.to_owned()));}
        out.into_any_element()
    }
    pub(super) fn render_process_segment(
        &self,
        session: &str,
        turn_id: &str,
        index: usize,
        snapshot: &Value,
        segment: &Value,
        meta: &TurnMeta,
        live: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        match segment["kind"].as_str().unwrap_or("") {
            "compaction" => self.render_compaction(session,index,&segment["compaction"],cx),
            "tool" => {
                let tool = snapshot["tools"]
                    .as_array()
                    .and_then(|a| a.iter().find(|t| t["toolCallId"] == segment["toolCallId"]))
                    .cloned()
                    .unwrap_or(Value::Null);
                self.render_tool_row(session, index, &tool, meta.status == "running", cx)
            }
            "assistant_text" => {
                let scope = self.response_scope(session, turn_id, format!("process-{index}"), cx);
                self.render_stream_markdown(session, &scope,
                    segment["text"].as_str().unwrap_or(""), live, cx)
                .into_any_element()
            }
            "user_input" => {
                // Injected input owns its timestamp, attachments, annotations and
                // client ID, while remaining a presentation slice of this turn.
                let mut input_meta=meta.clone();
                input_meta.started=segment["startedAt"].as_i64().or_else(||segment["startedAt"].as_str().and_then(|s|chrono::DateTime::parse_from_rfc3339(s).ok()).map(|t|t.timestamp_millis())).unwrap_or(meta.started);
                self.render_user_prompt(session,&Message{
                    kind:"user".into(),text:segment["text"].as_str().unwrap_or("").into(),
                    key:segment["clientId"].as_str().map(str::to_owned).unwrap_or_else(||format!("steering-{index}")),detail:segment.clone(),
                },&input_meta,false,cx).mb_0().into_any_element()
            },
            kind => {
                let tool = if kind == "tool" {
                    snapshot["tools"]
                        .as_array()
                        .and_then(|a| a.iter().find(|t| t["toolCallId"] == segment["toolCallId"]))
                        .cloned()
                        .unwrap_or(Value::Null)
                } else {
                    segment.clone()
                };
                let thought_live = kind=="thought" && live;
                let text = if kind == "thought" {
                    if thought_live {self.translated("chat.thinking")} else {
                        self.translated("chat.thoughtFor").replace("{seconds}",&meta.thoughts.seconds(segment["messageId"].as_str().unwrap_or(""),meta.ended).to_string())
                    }
                } else if kind == "compaction" {
                    self.tr("Compacting context", "正在压缩上下文").into()
                } else {
                    tool["title"].as_str().unwrap_or("Tool call").to_owned()
                };
                let key = format!("activity:{}:{index}", session);
                let collapse_key = format!("{key}-body");
                let anchor_session = session.to_string();
                let open = self.expanded.contains(&key);
                let detail = tool.clone();
                let is_thought = kind=="thought";
                let mut row = div().py(px(2.)).flex().flex_col().child(
                    div()
                        .id(("process-tool", index))
                        .focusable().tab_stop(true)
                        .child(crate::accessibility::disclosure_marker(key.clone(), text.clone(), open))
                        .group("process-row")
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(px(self.layout().transcript.process_leading))
                        .text_size(px(self.layout().type_scale.ui))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(self.theme.subtle)
                        .cursor_pointer()
                        .hover(|d|d.text_color(self.theme.fg))
                        .when(!thought_live,|d| d.child(icon(if is_thought {"brain.svg"} else {"list-checks.svg"},self.layout().control.icon)))
                        .child(if thought_live {
                            crate::chat_animation::shimmer(format!("{key}-shimmer"),text,self.theme,13.,24.)
                        } else {div().child(text).into_any_element()})
                        .child(crate::chat_animation::activity_chevron(format!("{key}-chevron"),key.clone(),open,self.theme))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.begin_disclosure_anchor(&anchor_session, &key, cx);
                            if !s.expanded.remove(&key) {
                                s.expanded.insert(key.clone());
                            }
                            cx.notify()
                        })),
                );
                let text = if kind == "thought" { segment["text"].as_str().unwrap_or("").to_owned() } else { tool_detail(&tool) };
                let turn=turn_id.to_owned();
                let live = kind=="thought" && live;
                let session = session.to_string();
                row = row.child(self.animated_body(collapse_key, open, cx, move |view, cx| {
                    let scope = view.response_scope(&session, &turn, format!("thought-{index}"), cx);
                    if is_thought {
                        return div().ml(px(20.)).mt(px(4.)).min_w_0()
                            .child(view.render_stream_markdown(&session, &scope, &text, live, cx)).into_any_element();
                    }
                    div().pt_2().child(div().ml_4().pl_3().border_l_1().border_color(view.theme.border)
                        .child(view.render_stream_markdown(&session, &scope, &text, live, cx))
                        .child(view.button(format!("inspect-tool-{index}"), "Inspect event")
                            .on_click(cx.listener(move |view, _, _, cx| {view.popup=Some(Popup::Raw(detail.clone()));cx.notify();}))))
                        .into_any_element()
                }).always_mounted().immediate());
                row.child(self.render_mcp_app(&tool, cx)).into_any_element()
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn history_replay_observes_persisted_thought_time_once() {
        let mut chat=Chat::default();
        super::super::replay_at(&mut chat,"user_prompt",&json!({"turn_id":"old","text":"question"}),1000);
        super::super::replay_at(&mut chat,"agent_thought",&json!({"text":"thought"}),2000);
        super::super::replay_at(&mut chat,"agent_thought",&json!({"text":"more"}),3500);
        super::super::replay_at(&mut chat,"agent_message",&json!({"text":"answer"}),4200);
        super::super::replay_at(&mut chat,"turn_complete",&json!({"turn_id":"old","stop_reason":"end_turn"}),8000);
        let meta=&chat.turn_meta["old"];
        assert_eq!(meta.started,1000);assert_eq!(meta.ended,Some(8000));
        assert_eq!(meta.thoughts.seconds("",meta.ended),3);
    }
    #[::core::prelude::v1::test]
    fn authoritative_start_clears_recovery_and_running_clock_ignores_old_end() {
        let mut chat=Chat::default();chat.last_turn="turn".into();
        chat.turn_meta.insert("turn".into(),TurnMeta{started:1000,ended:Some(2000),status:"cancelled".into(),stop_reason:"interrupted".into(),error:Some("old connection".into()),..Default::default()});
        assert_eq!(elapsed_seconds(&chat.turn_meta["turn"],true,9001),9);
        assert_eq!(elapsed_seconds(&chat.turn_meta["turn"],false,9001),1);
        update_meta(&mut chat,"turn_started",&json!({"turn_id":"turn"}),3000);
        let meta=&chat.turn_meta["turn"];assert_eq!(meta.started,1000);assert_eq!(meta.status,"running");assert!(meta.ended.is_none());assert!(meta.error.is_none());assert!(meta.stop_reason.is_empty());
        assert_eq!(elapsed_seconds(meta,true,9001),9);
    }
    #[::core::prelude::v1::test]
    fn injected_input_keeps_parent_clock_and_closes_thought_span() {
        for legacy in [false,true] {
            let mut chat=Chat::default();chat.last_turn="parent".into();
            update_meta(&mut chat,"user_prompt",&json!({"turn_id":"parent"}),1000);
            update_meta(&mut chat,"turn_started",&json!({"turn_id":"parent"}),1100);
            update_meta(&mut chat,"agent_thought",&json!({"turn_id":"parent","text":"thinking"}),2000);
            update_meta(&mut chat,"openma_event",&json!({"type":"user.message","turn_id":if legacy{"parent"}else{"input"},"data":{"input_kind":"steering","outcome":"injected","active_turn_id":"parent","client_id":"input","text":"change"}}),3500);
            assert_eq!(chat.turn_meta.len(),1);let meta=&chat.turn_meta["parent"];
            assert_eq!(meta.started,1000);assert_eq!(meta.status,"running");assert_eq!(meta.thoughts.seconds("",None),2);
        }
    }
    #[::core::prelude::v1::test]
    fn process_boundary_preserves_chronology_and_final_answer() {
        assert_eq!(
            process_end(&[json!({"kind":"assistant_text","text":"answer"})]),
            None
        );
        assert_eq!(
            process_end(&[
                json!({"kind":"assistant_text","text":"progress"}),
                json!({"kind":"tool"}),
                json!({"kind":"assistant_text","text":"answer"})
            ]),
            Some(1)
        );
        assert_eq!(
            process_end(&[json!({"kind":"assistant_text","phase":"commentary"})]),
            Some(0)
        );
    }
}
