//! Native rendering of the original ChatTurn/UserPromptBubble and common 0.11.1
//! AgentUITurnView process boundary. Layout values live in LayoutTokens::transcript.
use super::*;
#[derive(Clone, Default)]
pub(super) struct TurnMeta {
    pub started: i64,
    pub ended: Option<i64>,
    pub status: String,
    pub stop_reason: String,
    pub error: Option<String>,
}
pub(super) struct TranscriptState {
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
pub(super) fn process_end(items: &[Value]) -> Option<usize> {
    items
        .iter()
        .rposition(|item| item["kind"] != "assistant_text" || item["phase"] == "commentary")
}
pub(super) fn update_meta(chat: &mut Chat, kind: &str, v: &Value, at: i64) {
    let id = v["turn_id"]
        .as_str()
        .or(v["client_id"].as_str())
        .unwrap_or(&chat.last_turn)
        .to_string();
    if id.is_empty() {
        return;
    }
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
    match kind {
        "user_prompt" | "user.message" => t.started = at,
        "turn_started" | "turn.started" => t.status = "running".into(),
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
            .pb(px(l.transcript.bottom))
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
            let turn = div()
                .id(("turn-frame", *index))
                .group("transcript-turn")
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
        let snapshot = projection.map(|m| &m.detail).unwrap_or(&Value::Null);
        let timeline = snapshot["timeline"].as_array().cloned().unwrap_or_default();
        let running = meta.status == "running" || (chat.running && meta.status.is_empty() && last);
        let pending = meta.status == "pending" || chat.starting && last;
        let process_end = process_end(&timeline);
        let has_plan = snapshot["planDocument"].is_object()
            || snapshot["tools"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|t| t["toolName"] == "ExitPlanMode" && t["rawInput"]["plan"].is_string());
        let has_process = process_end.is_some() || has_plan || running && timeline.is_empty();
        let key = format!("process:{}:{}", session, user.key);
        let open = running || self.expanded.contains(&key);
        let elapsed = ((meta.ended.unwrap_or_else(now) - meta.started).max(0) + 999) / 1000;
        let mut response = div().flex().flex_col().gap(px(l.transcript.block_gap));
        if has_process {
            let header = self.tr(
                if running { "Working for" } else { "Worked for" },
                if running { "工作中" } else { "已工作" },
            );
            let label = if self.zh() {
                format!("{header} {elapsed} 秒")
            } else {
                format!("{header} {elapsed}s")
            };
            let mut process = div()
                .flex()
                .flex_col()
                .gap(px(l.transcript.block_gap))
                .child(
                    div()
                        .id(ElementId::Name(format!("process-header-{index}").into()))
                        .flex()
                        .items_center()
                        .gap_2()
                        .w_full()
                        .pb(px(l.px(4.)))
                        .border_b_1()
                        .border_color(self.theme.border)
                        .text_size(px(l.type_scale.ui))
                        .line_height(px(l.transcript.process_leading))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(self.theme.subtle)
                        .child(label)
                        .when(!running, |d| {
                            d.child(
                                icon(
                                    if open {
                                        "chevron-down.svg"
                                    } else {
                                        "chevron-right.svg"
                                    },
                                    l.control.icon,
                                )
                                .text_color(self.theme.subtle),
                            )
                            .cursor_pointer()
                            .on_click(cx.listener(
                                move |s, _, _, cx| {
                                    if !s.expanded.remove(&key) {
                                        s.expanded.insert(key.clone());
                                    }
                                    cx.notify()
                                },
                            ))
                        }),
                );
            if open {
                if has_plan {
                    process =
                        process.child(self.render_plan_document(session, index, snapshot, cx));
                }
                let limit = process_end.map(|n| n + 1).unwrap_or(0);
                process = process.child(self.render_activity_sequence(
                    session,
                    index * 10000,
                    snapshot,
                    &timeline[..limit],
                    meta,
                    cx,
                ));
            }
            response = response.child(process);
        }
        for (part, segment) in timeline
            .iter()
            .enumerate()
            .skip(process_end.map(|n| n + 1).unwrap_or(0))
        {
            if segment["kind"] == "assistant_text" {
                let scope = self.response_scope(session, &user.key, format!("final-{part}"), cx);
                response = response.child(self.render_visualized_markdown(
                    session,
                    &scope.surface,
                    segment["text"].as_str().unwrap_or(""),
                    Some(&scope),
                    cx,
                ));
            }
        }
        let tools = snapshot["tools"].as_array();
        let running_tool = tools.is_some_and(|a| {
            a.iter()
                .any(|t| matches!(t["status"].as_str(), Some("pending" | "in_progress")))
        });
        let live_thought = timeline.last().is_some_and(|s| s["kind"] == "thought");
        if pending || running && !running_tool && !live_thought {
            response = response.child(
                div()
                    .h(px(l.transcript.process_leading))
                    .text_size(px(l.type_scale.ui))
                    .line_height(px(l.transcript.process_leading))
                    .text_color(self.theme.muted)
                    .child(if pending {
                        self.tr("Sending…", "发送中…")
                    } else {
                        self.tr("Thinking…", "思考中…")
                    }),
            );
        }
        if meta.status == "cancelled" {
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
                    .text_color(if meta.stop_reason == "refusal" {
                        self.theme.muted
                    } else {
                        self.theme.feedback.warning
                    })
                    .child(stop),
            );
        }
        let answer = snapshot["assistantText"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_string();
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
    pub(super) fn render_process_segment(
        &self,
        session: &str,
        index: usize,
        snapshot: &Value,
        segment: &Value,
        meta: &TurnMeta,
        cx: &Context<Self>,
    ) -> AnyElement {
        match segment["kind"].as_str().unwrap_or("") {
            "tool" => {
                let tool = snapshot["tools"]
                    .as_array()
                    .and_then(|a| a.iter().find(|t| t["toolCallId"] == segment["toolCallId"]))
                    .cloned()
                    .unwrap_or(Value::Null);
                self.render_tool_row(session, index, &tool, meta.status == "running", cx)
            }
            "assistant_text" => {
                let turn = self
                    .chats
                    .get(session)
                    .and_then(|c| {
                        c.messages
                            .iter()
                            .find(|m| m.kind == "projection" && m.detail == *snapshot)
                    })
                    .map(|m| m.key.as_str())
                    .unwrap_or("");
                let scope = self.response_scope(session, turn, format!("process-{index}"), cx);
                self.render_visualized_markdown(
                    session,
                    &scope.surface,
                    segment["text"].as_str().unwrap_or(""),
                    Some(&scope),
                    cx,
                )
                .into_any_element()
            }
            "user_input" => self
                .render_user_prompt(
                    session,
                    &Message {
                        kind: "user".into(),
                        text: segment["text"].as_str().unwrap_or("").into(),
                        key: format!("steering-{index}"),
                        detail: segment.clone(),
                    },
                    meta,
                    false,
                    cx,
                )
                .into_any_element(),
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
                let text = if kind == "thought" {
                    self.tr("Thinking", "思考").into()
                } else if kind == "compaction" {
                    self.tr("Compacting context", "正在压缩上下文").into()
                } else {
                    tool["title"].as_str().unwrap_or("Tool call").to_owned()
                };
                let key = format!("activity:{}:{index}", session);
                let open = self.expanded.contains(&key);
                let detail = tool.clone();
                let mut row = div().flex().flex_col().gap_2().child(
                    div()
                        .id(("process-tool", index))
                        .group("process-row")
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(px(self.layout().transcript.process_leading))
                        .text_size(px(self.layout().type_scale.ui))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(self.theme.subtle)
                        .cursor_pointer()
                        .child(
                            icon(
                                if kind == "thought" {
                                    "brain.svg"
                                } else {
                                    "list-checks.svg"
                                },
                                self.layout().control.icon,
                            )
                            .text_color(self.theme.subtle),
                        )
                        .child(text)
                        .child(
                            icon(
                                if open {
                                    "chevron-down.svg"
                                } else {
                                    "chevron-right.svg"
                                },
                                self.layout().control.icon,
                            )
                            .text_color(self.theme.subtle)
                            .when(!open, |d| {
                                d.opacity(0.).group_hover("process-row", |d| d.opacity(1.))
                            }),
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if !s.expanded.remove(&key) {
                                s.expanded.insert(key.clone());
                            }
                            cx.notify()
                        })),
                );
                if open {
                    let text = if kind == "thought" {
                        segment["text"].as_str().unwrap_or("").into()
                    } else {
                        tool_detail(&tool)
                    };
                    row = row.child(
                        div()
                            .ml_4()
                            .pl_3()
                            .border_l_1()
                            .border_color(self.theme.border)
                            .child(crate::markdown::render_in(
                                &text,
                                self.theme,
                                Some(&self.cwd),
                            ))
                            .child(
                                self.button(format!("inspect-tool-{index}"), "Inspect event")
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.popup = Some(Popup::Raw(detail.clone()));
                                        cx.notify()
                                    })),
                            ),
                    );
                }
                row.child(self.render_mcp_app(&tool, cx)).into_any_element()
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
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
