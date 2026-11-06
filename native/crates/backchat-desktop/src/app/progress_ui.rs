//! ComposerProgress/GoalEditDialog: confirmed ACP state and queue operations.
use super::*;
pub(super) struct ProgressUi {
    editor: Entity<TextInput>,
    queue_editor: Entity<TextInput>,
    editing_goal: Option<(String, String)>,
    editing_queue: Option<(String, String)>,
    dismissed: HashMap<String, String>,
    plan_open: bool,
}
impl ProgressUi {
    pub fn new(cx: &mut Context<Backchat>) -> Self {
        Self {
            editor: cx.new(|cx| {
                let mut input = TextInput::new("", true, cx);
                input.enter_inserts_newline = true;
                input.min_height = 126.;
                input
            }),
            queue_editor: cx.new(|cx| {
                let mut input = TextInput::new("", false, cx);
                input.font_size = 12.;
                input.min_height = 24.;
                input
            }),
            editing_goal: None,
            editing_queue: None,
            dismissed: HashMap::new(),
            plan_open: false,
        }
    }
    pub fn apply_theme(&self, t: Theme, cx: &mut Context<Backchat>) {
        for input in [&self.editor, &self.queue_editor] {
            input.update(cx, |i, cx| {
                i.foreground = t.fg;
                i.hint = t.subtle;
                cx.notify()
            });
        }
    }
}
pub(super) fn normalized_goal(meta: &Value) -> Option<Value> {
    for scope in [meta, &meta["codex"]] {
        if let Some(value) = scope.get("goal") {
            if value.is_null() {
                return Some(Value::Null);
            }
            let objective = value["objective"].as_str()?.trim();
            let status = value["status"].as_str()?.trim();
            if objective.is_empty() || status.is_empty() {
                return None;
            }
            let mut goal = json!({"objective":objective,"status":status});
            if let Some(method) = value["controlMethod"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                goal["controlMethod"] = json!(method)
            }
            for key in ["createdAt", "tokenBudget", "tokensUsed", "timeUsedSeconds"] {
                if let Some(n) = value[key].as_f64().filter(|v| {
                    v.is_finite()
                        && *v
                            >= if key == "createdAt" {
                                f64::MIN_POSITIVE
                            } else {
                                0.
                            }
                }) {
                    goal[key] = value[key].clone()
                }
            }
            return Some(goal);
        }
    }
    None
}
pub(super) fn active_goal(meta: &Value) -> Option<Value> {
    normalized_goal(meta).map(|goal| {
        if matches!(
            goal["status"]
                .as_str()
                .map(|s| s.trim().to_lowercase())
                .as_deref(),
            Some("complete" | "completed")
        ) {
            Value::Null
        } else {
            goal
        }
    })
}
fn goal_key(goal: &Value) -> String {
    format!(
        "goal\u{1f}{}\u{1f}{}",
        goal["objective"].as_str().unwrap_or(""),
        goal.get("tokenBudget")
            .map(Value::to_string)
            .unwrap_or_default()
    )
}
impl Backchat {
    pub(super) fn progress_escape(&mut self) -> bool {
        if self.progress_ui.editing_goal.take().is_some()
            || self.progress_ui.editing_queue.take().is_some()
            || self.progress_ui.plan_open
        {
            self.progress_ui.plan_open = false;
            true
        } else {
            false
        }
    }
    pub(super) fn install_progress_handlers(&self, w: &mut Window, cx: &mut Context<Self>) {
        cx.subscribe_in(
            &self.progress_ui.editor,
            w,
            |s, _, event, w, cx| match event {
                InputEvent::Submit { .. } => s.save_goal(w, cx),
                InputEvent::Escape => {
                    s.progress_ui.editing_goal = None;
                    cx.notify()
                }
                InputEvent::Changed(text) => {
                    let mut count = 0;
                    let end = text.char_indices().find_map(|(i, c)| {
                        count += c.len_utf16();
                        (count > 4000).then_some(i)
                    });
                    if let Some(end) = end {
                        let text = text[..end].to_string();
                        s.progress_ui
                            .editor
                            .update(cx, |i, cx| i.set_text(text, cx));
                    }
                }
                _ => {}
            },
        )
        .detach();
        cx.subscribe_in(
            &self.progress_ui.queue_editor,
            w,
            |s, _, event, _, cx| match event {
                InputEvent::Submit { .. } => s.save_queued(cx),
                InputEvent::Escape => {
                    s.progress_ui.editing_queue = None;
                    cx.notify()
                }
                _ => {}
            },
        )
        .detach();
    }
    fn latest_tasks_for(&self, session: &str) -> Vec<Value> {
        self.chats
            .get(session)
            .and_then(|c| {
                c.messages
                    .iter()
                    .rev()
                    .find(|m| m.kind == "projection" && m.detail["hasPlanLifecycle"] == true)
            })
            .and_then(|m| m.detail["plan"].as_array())
            .cloned()
            .unwrap_or_default()
    }
    pub(super) fn render_composer_progress(&self, cx: &Context<Self>) -> Div {
        self.render_composer_progress_for(&self.active, cx)
    }
    pub(super) fn render_composer_progress_for(&self, session: &str, cx: &Context<Self>) -> Div {
        let Some(chat) = self.chats.get(session) else {
            return div();
        };
        let goal = &chat.goal;
        let show_goal =
            goal.is_object() && self.progress_ui.dismissed.get(session) != Some(&goal_key(goal));
        let tasks = self.latest_tasks_for(session);
        let mut all = div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.));
        if !tasks.is_empty() {
            let completed = tasks.iter().filter(|t| t["status"] == "completed").count();
            let label = format!(
                "{}: {completed} / {}",
                self.translated("chat.plan"),
                tasks.len()
            );
            let mut dock = div()
                .relative()
                .h(px(32.))
                .mb(px(10.))
                .flex()
                .justify_center()
                .child(
                    self.button("plan-activity-dock", "")
                        .size(px(32.))
                        .child(icon("list-checks.svg", 14.).text_color(self.theme.feedback.info))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.progress_ui.plan_open = !s.progress_ui.plan_open;
                            cx.notify()
                        })),
                );
            if self.progress_ui.plan_open {
                let mut list = div()
                    .w(px(420.))
                    .max_w_full()
                    .p_3()
                    .rounded_lg()
                    .bg(self.theme.panel)
                    .border_1()
                    .border_color(self.theme.border)
                    .shadow_lg()
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(label),
                    );
                for (i, task) in tasks.iter().enumerate() {
                    let status = task["status"].as_str().unwrap_or("pending");
                    list = list.child(
                        div()
                            .id(("plan-step", i))
                            .mt_2()
                            .flex()
                            .items_start()
                            .gap_2()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .child(
                                icon(
                                    if status == "completed" {
                                        "check.svg"
                                    } else {
                                        "circle.svg"
                                    },
                                    14.,
                                )
                                .text_color(
                                    if status == "completed" {
                                        self.theme.feedback.success
                                    } else {
                                        self.theme.subtle
                                    },
                                ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(if status == "completed" {
                                        self.theme.subtle
                                    } else {
                                        self.theme.fg
                                    })
                                    .when(status == "completed", |d| d.line_through())
                                    .child(task["content"].as_str().unwrap_or("").to_string()),
                            ),
                    );
                }
                dock = dock.child(
                    div()
                        .absolute()
                        .bottom(relative(1.))
                        .mb_2()
                        .left(px(-194.))
                        .child(list),
                );
            }
            all = all.child(dock);
        }
        let count = chat.queued_ids.len() + usize::from(show_goal);
        if count == 0 {
            return all;
        }
        let radius = self.layout().composer.radius;
        let mut cap = div()
            .mx(px(radius))
            .w_full()
            .h(px(count as f32 * 36.))
            .overflow_hidden()
            .rounded_t(px(radius))
            .border_1()
            .border_color(crate::theme::alpha(self.theme.border, 0.6))
            .bg(self.theme.panel);
        for (index, id) in chat.queued_ids.iter().enumerate() {
            let text = chat
                .messages
                .iter()
                .find(|m| m.kind == "user" && m.key == *id)
                .map(|m| m.text.clone())
                .unwrap_or_default();
            let editing = self
                .progress_ui
                .editing_queue
                .as_ref()
                .is_some_and(|(s, t)| s == session && t == id);
            let mut row = div()
                .h(px(36.))
                .flex()
                .items_center()
                .gap(px(10.))
                .px_4()
                .text_size(px(12.))
                .child(icon("grip-vertical.svg", 16.).text_color(self.theme.subtle));
            if editing {
                row = row
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .border_1()
                            .border_color(self.theme.border)
                            .rounded_md()
                            .bg(self.theme.bg)
                            .child(self.progress_ui.queue_editor.clone()),
                    )
                    .child(
                        self.button("queue-edit-save", "Save")
                            .on_click(cx.listener(|s, _, _, cx| s.save_queued(cx))),
                    );
            } else {
                let turn = id.clone();
                let owner = session.to_string();
                row = row
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(self.theme.muted)
                            .child(text.clone()),
                    )
                    .child(
                        self.button(format!("queue-edit-{index}"), "")
                            .child(icon("pencil.svg", 14.))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.progress_ui.editing_queue = Some((owner.clone(), turn.clone()));
                                s.progress_ui
                                    .queue_editor
                                    .update(cx, |i, cx| i.set_text(text.clone(), cx));
                                w.focus(&s.progress_ui.queue_editor.read(cx).focus);
                                cx.notify()
                            })),
                    );
                for (offset, glyph) in [(-1_i32, "arrow-up.svg"), (1, "arrow-down.svg")] {
                    let target = index as i32 + offset;
                    if target < 0 || target >= chat.queued_ids.len() as i32 {
                        continue;
                    }
                    let turn = id.clone();
                    let owner = session.to_string();
                    row = row.child(
                        self.button(format!("queue-move-{index}-{offset}"), "")
                            .child(icon(glyph, 14.))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.command(Command::MoveQueued {
                                    local_id: owner.clone(),
                                    turn_id: turn.clone(),
                                    index: target as usize,
                                });
                                cx.notify()
                            })),
                    );
                }
                if chat.initialized.pointer("/_meta/steering/supported") == Some(&json!(true)) {
                    let turn = id.clone();
                    let owner = session.to_string();
                    row = row.child(
                        self.button(format!("queue-send-{index}"), "")
                            .child(icon("send.svg", 14.))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.command(Command::SteerQueued {
                                    local_id: owner.clone(),
                                    turn_id: turn.clone(),
                                });
                                cx.notify()
                            })),
                    );
                }
            }
            let turn = id.clone();
            let owner = session.to_string();
            row = row.child(
                self.button(format!("queue-delete-{index}"), "")
                    .child(icon("trash.svg", 14.))
                    .on_click(
                        cx.listener(move |s, _, _, cx| s.remove_queued_for(&owner, &turn, cx)),
                    ),
            );
            cap = cap.child(row);
        }
        if show_goal {
            let status = goal["status"].as_str().unwrap_or("").trim().to_lowercase();
            let key = match status.as_str() {
                "active" | "in_progress" => "chat.goalActive",
                "paused" => "chat.goalPaused",
                "stalled" => "chat.goalStalled",
                "complete" | "completed" => "chat.goalComplete",
                "blocked" => "chat.goalBlocked",
                _ => "chat.goalStatus",
            };
            let mut row = div()
                .h(px(36.))
                .px_4()
                .flex()
                .items_center()
                .gap(px(10.))
                .text_size(px(14.))
                .line_height(px(20.))
                .child(icon("target.svg", 16.).text_color(
                    if matches!(status.as_str(), "complete" | "completed") {
                        self.theme.feedback.success
                    } else if status == "blocked" {
                        self.theme.danger
                    } else {
                        self.theme.muted
                    },
                ))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.translated(key)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(self.theme.muted)
                        .child(goal["objective"].as_str().unwrap_or("").to_string()),
                );
            let elapsed = goal["createdAt"]
                .as_f64()
                .map(|at| ((transcript::now() as f64 - at) / 1000.).max(0.))
                .or(goal["timeUsedSeconds"].as_f64());
            if let Some(seconds) = elapsed {
                row = row.child(
                    div()
                        .text_color(self.theme.subtle)
                        .child(format!("· {}", elapsed_label(seconds))),
                )
            }
            if let Some(budget) =
                token_budget(goal["tokensUsed"].as_f64(), goal["tokenBudget"].as_f64())
            {
                row = row.child(
                    div()
                        .text_color(self.theme.subtle)
                        .child(format!("· {budget}")),
                )
            }
            let supports = chat.commands.iter().any(|c| {
                c["name"].as_str().is_some_and(|s| {
                    s.trim()
                        .trim_start_matches('/')
                        .eq_ignore_ascii_case("goal")
                })
            });
            if supports && matches!(status.as_str(), "active" | "in_progress" | "paused") {
                let owner = session.to_string();
                row = row.child(
                    self.button("goal-edit", "")
                        .child(icon("pencil.svg", 14.))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            let objective = s
                                .chats
                                .get(&owner)
                                .and_then(|c| c.goal["objective"].as_str())
                                .unwrap_or("")
                                .to_string();
                            s.progress_ui.editing_goal = Some((owner.clone(), objective.clone()));
                            s.progress_ui
                                .editor
                                .update(cx, |i, cx| i.set_text(objective, cx));
                            w.focus(&s.progress_ui.editor.read(cx).focus);
                            cx.notify()
                        })),
                );
                let action = if status == "paused" {
                    "resume"
                } else {
                    "pause"
                };
                let owner = session.to_string();
                row = row.child(
                    self.button("goal-pause-resume", "")
                        .child(icon(
                            if action == "resume" {
                                "play.svg"
                            } else {
                                "pause.svg"
                            },
                            14.,
                        ))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            let id = owner.clone();
                            if action == "pause" && s.chats.get(&id).is_some_and(|c| c.running) {
                                s.command(Command::Cancel {
                                    local_id: id.clone(),
                                })
                            }
                            s.send_goal_command(&id, action, cx)
                        })),
                );
            }
            let key = goal_key(goal);
            let owner = session.to_string();
            row = row.child(
                self.button("goal-dismiss", "")
                    .child(icon("trash.svg", 14.))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.progress_ui.dismissed.insert(owner.clone(), key.clone());
                        cx.notify()
                    })),
            );
            cap = cap.child(row);
        }
        all.child(div().w_full().px(px(radius)).child(cap.mx_0()))
    }
    pub(super) fn render_goal_chip(&self, cx: &Context<Self>) -> Div {
        self.render_goal_chip_for(&self.active, cx)
    }
    pub(super) fn render_goal_chip_for(&self, session: &str, cx: &Context<Self>) -> Div {
        let Some(goal) = self
            .chats
            .get(session)
            .map(|c| &c.goal)
            .filter(|g| g.is_object())
        else {
            return div();
        };
        let owner = session.to_string();
        let method = goal["controlMethod"].as_str().map(str::to_owned);
        div().child(
            self.button("goal-state", "")
                .flex()
                .gap_1()
                .child(icon("target.svg", 14.))
                .child(self.translated("chat.goalStatus"))
                .child(icon("x.svg", 12.))
                .on_click(cx.listener(move |s, _, _, cx| {
                    if let Some(method) = &method {
                        s.call_session_control(&owner, method, json!({"action":"clear"}), cx)
                    } else {
                        let id = owner.clone();
                        s.send_goal_command(&id, "clear", cx)
                    }
                    cx.notify()
                })),
        )
    }
    fn ensure_existing_session_started(&mut self, session: &str, cx: &mut Context<Self>) -> bool {
        if self
            .chats
            .get(session)
            .is_some_and(|c| c.ready || c.starting || c.configuring)
        {
            return true;
        }
        let row = self
            .sessions
            .iter()
            .find(|r| r.id == session)
            .cloned()
            .or_else(|| {
                self.store
                    .as_ref()
                    .and_then(|s| s.get_session(session).ok().flatten())
            });
        let Some(row) = row else {
            self.notice =
                Some("Could not resume this conversation: saved session is unavailable.".into());
            cx.notify();
            return false;
        };
        let Some(agent) = self
            .agents
            .iter()
            .find(|a| a.id == row.agent_id && a.installed)
            .cloned()
        else {
            self.notice =
                Some("Could not resume this conversation: its agent is not installed.".into());
            cx.notify();
            return false;
        };
        self.chats.entry(session.into()).or_default().starting = true;
        let options = self.session_options(session, &agent.id);
        self.command(Command::StartConfigured {
            start: StartSession {
                local_id: session.into(),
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
            },
            options,
        });
        true
    }
    fn call_session_control(
        &mut self,
        session: &str,
        method: &str,
        params: Value,
        cx: &mut Context<Self>,
    ) {
        if !self.ensure_existing_session_started(session, cx) {
            return;
        }
        if self
            .chats
            .get(session)
            .is_some_and(|c| c.ready && !c.configuring)
        {
            self.command(Command::Call {
                local_id: session.into(),
                method: method.into(),
                params,
            });
        } else {
            self.chats
                .entry(session.into())
                .or_default()
                .pending_calls
                .push((method.into(), params));
        }
    }
    fn send_goal_command(&mut self, session: &str, args: &str, cx: &mut Context<Self>) {
        if args.contains(['\r', '\n']) {
            self.notice =
                Some("Invalid ACP command arguments: line breaks are not supported.".into());
            cx.notify();
            return;
        }
        if !self.ensure_existing_session_started(session, cx) {
            return;
        }
        let text = format!("/goal {}", args.trim());
        let turn = format!("control-{}", Uuid::new_v4());
        if let Some(runtime) = &self.runtime {
            if let Err(e) = runtime.remember_prompt(
                session,
                &turn,
                json!({"client_id":turn,"text":text,"skip_user_prompt":true}),
            ) {
                self.notice = Some(format!("Could not update progress: {e}"));
                cx.notify();
                return;
            }
        }
        begin_control_turn(self.chats.entry(session.into()).or_default(), &turn);
        let prompt = vec![json!({"type":"text","text":text})];
        let chat = self.chats.get_mut(session).unwrap();
        if chat.ready && !chat.configuring {
            self.command(Command::Prompt {
                local_id: session.into(),
                turn_id: turn,
                prompt,
            });
        } else {
            chat.queued.push((turn, prompt));
        }
        cx.notify();
    }
    fn save_goal(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((session, old)) = self.progress_ui.editing_goal.take() {
            let value = self.progress_ui.editor.read(cx).text().trim().to_string();
            if !value.is_empty() && value != old.trim() {
                self.send_goal_command(&session, &value, cx)
            }
        }
        cx.notify();
    }
    fn save_queued(&mut self, cx: &mut Context<Self>) {
        let text = self
            .progress_ui
            .queue_editor
            .read(cx)
            .text()
            .trim()
            .to_string();
        if text.is_empty() {
            return;
        }
        if let Some((session, turn)) = self.progress_ui.editing_queue.take() {
            let mut prompt = None;
            if let Some(chat) = self.chats.get_mut(&session) {
                if let Some(user) = chat
                    .messages
                    .iter_mut()
                    .find(|m| m.kind == "user" && m.key == turn)
                {
                    let refs = user.detail["session_references"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    let annotations = user.detail["annotations"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    let attachments = user.detail["attachments"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    let wire = backchat_core::annotations::compose(
                        &mentions::prompt_context(&text, &refs),
                        &annotations,
                    );
                    let mut blocks = chat.queued_wire.get(&turn).cloned().unwrap_or_default();
                    if let Some(block) = blocks.iter_mut().find(|v| v["type"] == "text") {
                        block["text"] = json!(wire)
                    } else {
                        blocks.insert(0, json!({"type":"text","text":wire}));
                    }
                    user.text = crate::composer_logic::prompt_display_text(
                        &text,
                        &attachments,
                        annotations.len(),
                        refs.len(),
                        false,
                    );
                    user.detail["prompt_text"] = json!(text);
                    chat.queued_wire.insert(turn.clone(), blocks.clone());
                    prompt = Some(blocks);
                    if let Some(runtime) = &self.runtime {
                        let persisted = crate::composer_logic::prompt_display_text(
                            &text,
                            &attachments,
                            annotations.len(),
                            refs.len(),
                            true,
                        );
                        let _=runtime.remember_prompt(&session,&turn,json!({"text":persisted,"client_id":turn,"attachments":attachments,"session_references":refs,"annotations":annotations}));
                    }
                }
            }
            if let Some(prompt) = prompt {
                self.command(Command::UpdateQueued {
                    local_id: session,
                    turn_id: turn,
                    prompt,
                });
            }
        }
        cx.notify();
    }
    fn remove_queued_for(&mut self, session: &str, turn: &str, cx: &mut Context<Self>) {
        self.command(Command::RemoveQueued {
            local_id: session.into(),
            turn_id: turn.into(),
        });
        if let Some(chat) = self.chats.get_mut(session) {
            chat.messages.retain(|m| m.key != turn);
            chat.projectors.remove(turn);
            chat.turn_meta.remove(turn);
            chat.queued_ids.retain(|id| id != turn);
            chat.queued_wire.remove(turn);
            chat.projection_indices = chat
                .messages
                .iter()
                .enumerate()
                .filter(|(_, m)| m.kind == "projection")
                .map(|(i, m)| (m.key.clone(), i))
                .collect();
        }
        cx.notify();
    }
    pub(super) fn render_progress_overlay(&self, cx: &Context<Self>) -> Div {
        if self.progress_ui.editing_goal.is_none() {
            return div();
        }
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x00000040))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.progress_ui.editing_goal = None;
                    cx.notify()
                }),
            )
            .child(
                div()
                    .w(px(512.))
                    .max_w_full()
                    .rounded_xl()
                    .bg(self.theme.bg)
                    .border_1()
                    .border_color(self.theme.border)
                    .p_6()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .size(px(36.))
                            .rounded_xl()
                            .bg(self.theme.panel)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("target.svg", 16.)),
                    )
                    .child(
                        div()
                            .mt_3()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.translated("chat.editProgress")),
                    )
                    .child(
                        div()
                            .mt_4()
                            .px_3()
                            .py_2()
                            .rounded_xl()
                            .border_1()
                            .border_color(self.theme.control.focus_ring)
                            .child(self.progress_ui.editor.clone()),
                    )
                    .child(
                        div()
                            .mt_4()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                self.button("goal-edit-cancel", self.translated("common.cancel"))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(self.theme.border)
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.progress_ui.editing_goal = None;
                                        cx.notify()
                                    })),
                            )
                            .child(
                                self.button("goal-edit-save", self.translated("common.save"))
                                    .rounded_full()
                                    .bg(self.theme.fg)
                                    .text_color(self.theme.bg)
                                    .on_click(cx.listener(|s, _, w, cx| s.save_goal(w, cx))),
                            ),
                    ),
            )
    }
}
fn elapsed_label(seconds: f64) -> String {
    let seconds = seconds.max(0.).round() as u64;
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m {}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h {}m", seconds / 3600, seconds % 3600 / 60)
    }
}
fn token_count(n: f64) -> String {
    let n = n.round();
    if n < 1000. {
        format!("{n:.0}")
    } else if n < 10000. {
        format!(
            "{}k",
            format!("{:.1}", (n / 100.).round() / 10.).trim_end_matches(".0")
        )
    } else {
        format!("{}k", (n / 1000.).round())
    }
}
fn token_budget(used: Option<f64>, budget: Option<f64>) -> Option<String> {
    let budget = budget.filter(|n| n.is_finite() && *n > 0.)?;
    Some(format!(
        "{}/{}",
        token_count(used.filter(|n| n.is_finite() && *n > 0.).unwrap_or(0.)),
        token_count(budget)
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn matches_118_original_goal_and_clock_cases() {
        let rows: Vec<Value> =
            serde_json::from_str(include_str!("../assets/progress-ui-oracle.json")).unwrap();
        assert_eq!(rows.len(), 118);
        for (i, row) in rows.iter().enumerate() {
            let actual = match row["kind"].as_str().unwrap() {
                "goal" => {
                    let value = normalized_goal(&row["meta"]);
                    assert_eq!(value.is_some(), row["defined"] == true, "case {i}");
                    value.unwrap_or(Value::Null)
                }
                "elapsed" => json!(elapsed_label(row["input"].as_f64().unwrap())),
                "budget" => json!(token_budget(row["used"].as_f64(), row["budget"].as_f64())),
                _ => unreachable!(),
            };
            assert_eq!(actual, row["expected"], "case {i}");
        }
    }
}
