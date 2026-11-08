//! Native counterpart of pages/Scheduled.tsx, scheduled-page-model.ts and schedule-engine.ts.
use super::*;
use backchat_core::schedules::{
    ClaimedRun, CreateScheduleInput, ScheduleInfo, ScheduleStore, ScheduleTrigger,
    UpdateScheduleInput, wrap_scheduled_task_prompt,
};
use chrono::{TimeZone, Timelike};
use std::time::Instant;

pub(super) struct ScheduleState {
    pub store: Option<ScheduleStore>,
    rows: Vec<ScheduleInfo>,
    error: Option<String>,
    pub active: HashMap<String, (String, ClaimedRun)>,
    last_poll: Instant,
    last_refresh: Instant,
    last_success: Option<Instant>,
    tab: &'static str,
    expanded: Option<String>,
    editing: Option<String>,
    form_open: bool,
    select: Option<&'static str>,
    delete: Option<(String, String)>,
    name: Entity<TextInput>,
    prompt: Entity<TextInput>,
    when: Entity<TextInput>,
    timezone: Entity<TextInput>,
    source: String,
    target: &'static str,
    trigger: &'static str,
    notification: &'static str,
}
impl ScheduleState {
    pub fn new(root: &std::path::Path, cx: &mut Context<Backchat>) -> Self {
        let (store, error) = match ScheduleStore::open(root.join("schedules.db")) {
            Ok(s) => (Some(s), None),
            Err(e) => (None, Some(format!("Schedules couldn't be loaded: {e:#}"))),
        };
        let cached=store.as_ref().and_then(|s|s.list().ok());
        let last_success=cached.as_ref().map(|_|Instant::now());
        let rows=cached.unwrap_or_default();
        let name = cx.new(|cx| TextInput::new("", false, cx));
        let prompt = cx.new(|cx| TextInput::new("", true, cx));
        let when = cx.new(|cx| TextInput::new("", false, cx));
        let timezone = cx.new(|cx| TextInput::new("", false, cx));
        for input in [&name, &prompt, &when, &timezone] {
            cx.subscribe(input, |_, _, _, cx| cx.notify()).detach();
        }
        Self {
            store,
            rows,
            error,
            active: HashMap::new(),
            last_poll: Instant::now(),
            last_refresh: Instant::now(),
            last_success,
            tab: "all",
            expanded: None,
            editing: None,
            form_open: false,
            select: None,
            delete: None,
            name,
            prompt,
            when,
            timezone,
            source: String::new(),
            target: "current_task",
            trigger: "at",
            notification: "always",
        }
    }
    pub fn apply_theme(&self, t: Theme, cx: &mut Context<Backchat>) {
        for i in [&self.name, &self.prompt, &self.when, &self.timezone] {
            i.update(cx, |i, cx| {
                i.foreground = t.fg;
                i.hint = t.subtle;
                i.font_size = 12.;
                cx.notify()
            });
        }
    }
    pub(super) fn refresh(&mut self) {
        if let Some(store) = &self.store {
            match store.list() {
                Ok(rows) => {
                    self.rows = rows;
                    self.last_success=Some(Instant::now());
                    self.error = None
                }
                Err(e) => self.error = Some(format!("Schedules couldn't be loaded: {e:#}")),
            }
        }
        self.last_refresh = Instant::now();
    }
}
impl Backchat {
    pub(super) fn poll_schedules(&mut self, cx: &mut Context<Self>) {
        if self.scheduler.last_poll.elapsed() < Duration::from_millis(250) {
            return;
        }
        self.scheduler.last_poll = Instant::now();
        if self.scheduler.last_refresh.elapsed() > Duration::from_secs(4) {
            self.scheduler.refresh();
            if self.page == Page::Scheduled {
                cx.notify()
            }
        }
        let due = match self.scheduler.store.as_ref().map(|s| s.due(None)) {
            Some(Ok(v)) => v,
            Some(Err(e)) => {
                self.scheduler.error = Some(format!("Could not read due schedules: {e:#}"));
                return;
            }
            None => return,
        };
        for schedule in due {
            if self
                .scheduler
                .active
                .values()
                .any(|(_, r)| r.schedule.id == schedule.id)
            {
                continue;
            }
            let claimed = match self
                .scheduler
                .store
                .as_mut()
                .unwrap()
                .begin_run(&schedule.id, None)
            {
                Ok(Some(r)) => r,
                Ok(None) => continue,
                Err(e) => {
                    self.notice = Some(format!("Could not start scheduled task: {e:#}"));
                    continue;
                }
            };
            let turn = Uuid::new_v4().to_string();
            match self.start_scheduled(&claimed, &turn) {
                Ok(session) => {
                    self.scheduler.active.insert(turn, (session, claimed));
                }
                Err(e) => {
                    self.finish_schedule(&claimed, None, Some(e.to_string()));
                }
            }
            self.scheduler.refresh();
            self.refresh();
            cx.notify();
        }
    }
    fn start_scheduled(&mut self, run: &ClaimedRun, turn: &str) -> anyhow::Result<String> {
        let schedule = &run.schedule;
        let agent = self
            .agents
            .iter()
            .find(|a| a.id == schedule.agent_id && a.installed)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Harness unavailable: {}", schedule.agent_id))?;
        let session = if schedule.target == "new_task" {
            Uuid::new_v4().to_string()
        } else {
            schedule.source_session_id.clone()
        };
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Session storage unavailable"))?;
        let old = store.get_session(&session)?;
        let source = store.get_session(&schedule.source_session_id)?;
        let cwd = if !schedule.cwd.is_empty() {
            PathBuf::from(&schedule.cwd)
        } else {
            self.root.join("workspaces").join(&session)
        };
        std::fs::create_dir_all(&cwd)?;
        if old.is_none() {
            store.upsert_session(&SessionInput {
                id: session.clone(),
                agent_id: agent.id.clone(),
                cwd: cwd.display().to_string(),
                title: Some(schedule.name.clone()),
                project_id: source.as_ref().and_then(|s| s.project_id.clone()),
                ..Default::default()
            })?;
        }
        if !self.chats.contains_key(&session) {
            let mut chat = Chat::default();
            for e in store.load_history(&session)? {
                if let Ok(v) = serde_json::from_str(&e.data) {
                    replay_at(&mut chat, &e.r#type, &v, e.ts)
                }
            }
            self.chats.insert(session.clone(), chat);
        }
        let text = wrap_scheduled_task_prompt(Some(&schedule.id), &schedule.name, &schedule.prompt);
        let prompt = vec![json!({"type":"text","text":text})];
        begin_turn(
            self.chats.get_mut(&session).unwrap(),
            turn,
            &text,
            json!({"scheduled_task":schedule.id}),
        );
        self.persist(
            &session,
            "user_prompt",
            json!({"text":text,"turn_id":turn,"scheduled_task":schedule.id}),
        );
        let runtime = self
            .runtime
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Agent runtime unavailable"))?;
        let chat = self.chats.get_mut(&session).unwrap();
        if chat.ready {
            runtime.send(Command::Prompt {
                local_id: session.clone(),
                turn_id: turn.into(),
                prompt,
            })?;
        } else {
            chat.queued.push((turn.into(), prompt));
            if !chat.starting {
                chat.starting = true;
                let agent_id = agent.id.clone();
                runtime.send(Command::StartConfigured {
                    start: StartSession {
                        local_id: session.clone(),
                        agent: AgentCommand {
                            program: agent.command,
                            args: agent.args,
                            env: agent.env.into_iter().collect(),
                        },
                        cwd,
                        acp_session_id: old.map(|s| s.acp_session_id).filter(|s| !s.is_empty()),
                        mcp_servers: self.config["mcp_servers"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default(),
                    },
                    options: SessionOptions {
                        agent_id: Some(agent_id),
                        ..Default::default()
                    },
                })?;
            }
        }
        Ok(session)
    }
    pub(super) fn schedule_event(&mut self, event: &Event) {
        let mut completed = Vec::new();
        match event {
            Event::TurnComplete {
                turn_id, result, ..
            } => {
                if self.scheduler.active.contains_key(turn_id) {
                    let error = (result["stopReason"] == "cancelled")
                        .then(|| "Scheduled task was cancelled".to_string());
                    completed.push((turn_id.clone(), error));
                }
            }
            Event::Error {
                local_id,
                turn_id,
                error,
            } => {
                let message = error["message"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| error.to_string());
                for (id, (session, _)) in &self.scheduler.active {
                    if session == local_id && turn_id.as_ref().is_none_or(|turn| turn == id) {
                        completed.push((id.clone(), Some(message.clone())));
                    }
                }
            }
            Event::Exited { local_id, code } => {
                for (id, (session, _)) in &self.scheduler.active {
                    if session == local_id {
                        completed.push((
                            id.clone(),
                            Some(format!(
                                "Agent exited ({code:?}) before the scheduled task completed"
                            )),
                        ));
                    }
                }
            }
            _ => {}
        }
        for (id, error) in completed {
            if let Some((session, run)) = self.scheduler.active.remove(&id) {
                self.finish_schedule(&run, Some(&session), error);
            }
        }
    }
    fn finish_schedule(&mut self, run: &ClaimedRun, session: Option<&str>, error: Option<String>) {
        if let Some(store) = &self.scheduler.store {
            if let Err(e) = store.finish_run(
                &run.run.id,
                if error.is_some() {
                    "failed"
                } else {
                    "succeeded"
                },
                if error.is_none() { session } else { None },
                error.as_deref(),
            ) {
                self.notice = Some(format!("Could not save scheduled run: {e:#}"));
            }
        }
        let policy = &run.schedule.notification_policy;
        if policy == "always" || (policy != "never" && error.is_some()) {
            let title = if error.is_some() {
                format!("{} failed", run.schedule.name)
            } else {
                run.schedule.name.clone()
            };
            let body = error.unwrap_or_else(|| "Scheduled task completed".into());
            self.notice = Some(format!("{title}\n{body}"));
            // Escape AppleScript literals separately from the shell (no shell interpolation).
            #[cfg(target_os = "macos")]
            {
                let quote = |s: &str| {
                    format!(
                        "\"{}\"",
                        s.replace('\\', "\\\\")
                            .replace('"', "\\\"")
                            .replace('\n', " ")
                            .replace('\r', " ")
                    )
                };
                let script = format!(
                    "display notification {} with title {}",
                    quote(&body),
                    quote(&title)
                );
                let _ = std::process::Command::new("/usr/bin/osascript")
                    .args(["-e", &script])
                    .spawn();
            }
        }
        self.scheduler.refresh();
    }
    fn edit_schedule(&mut self, id: Option<String>, w: &mut Window, cx: &mut Context<Self>) {
        let row = id
            .as_ref()
            .and_then(|id| self.scheduler.rows.iter().find(|s| &s.id == id))
            .cloned();
        let mut name = String::new();
        let mut prompt = String::new();
        let mut value = next_local_hour();
        let mut timezone = local_timezone();
        self.scheduler.source = self
            .sessions
            .first()
            .map(|s| s.id.clone())
            .unwrap_or_default();
        self.scheduler.trigger = "at";
        self.scheduler.target = "current_task";
        self.scheduler.notification = "always";
        if let Some(s) = row {
            name = s.name;
            prompt = s.prompt;
            self.scheduler.source = s.source_session_id;
            self.scheduler.target = if s.target == "new_task" {
                "new_task"
            } else {
                "current_task"
            };
            self.scheduler.notification = match s.notification_policy.as_str() {
                "failures" => "failures",
                "never" => "never",
                _ => "always",
            };
            match s.trigger {
                ScheduleTrigger::At { at } => {
                    value = chrono::DateTime::parse_from_rfc3339(&at)
                        .map(|d| {
                            d.with_timezone(&chrono::Local)
                                .format("%Y-%m-%dT%H:%M")
                                .to_string()
                        })
                        .unwrap_or(at)
                }
                ScheduleTrigger::Interval { every_ms } => {
                    self.scheduler.trigger = "interval";
                    value = (every_ms as f64 / 60_000.).to_string()
                }
                ScheduleTrigger::Cron {
                    expression,
                    timezone: t,
                } => {
                    self.scheduler.trigger = "cron";
                    value = expression;
                    timezone = t
                }
                ScheduleTrigger::Rrule { rule, timezone: t } => {
                    self.scheduler.trigger = "rrule";
                    value = rule;
                    timezone = t
                }
            }
        }
        for (input, value) in [
            (&self.scheduler.name, name),
            (&self.scheduler.prompt, prompt),
            (&self.scheduler.when, value),
            (&self.scheduler.timezone, timezone),
        ] {
            input.update(cx, |i, cx| i.set_text(value, cx));
        }
        self.scheduler.editing = id;
        self.scheduler.form_open = true;
        self.scheduler.select = None;
        self.scheduler.error = None;
        w.focus(&self.scheduler.name.read(cx).focus);
        cx.notify();
    }
    fn save_schedule(&mut self, cx: &mut Context<Self>) {
        let result = (|| -> anyhow::Result<()> {
            let s = &self.scheduler;
            let name = s.name.read(cx).text().trim().to_string();
            let prompt = s.prompt.read(cx).text().trim().to_string();
            if name.is_empty() || prompt.is_empty() {
                anyhow::bail!("Name and task instructions are required")
            }
            let trigger = build_trigger(
                s.trigger,
                &s.when.read(cx).text(),
                &s.timezone.read(cx).text(),
            )?;
            let store = s
                .store
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Schedule storage unavailable"))?;
            if let Some(id) = &s.editing {
                store.update(&UpdateScheduleInput {
                    id: id.clone(),
                    name: Some(name),
                    prompt: Some(prompt),
                    trigger: Some(trigger),
                    target: Some(s.target.into()),
                    notification_policy: Some(s.notification.into()),
                    ..Default::default()
                })?;
            } else {
                let source = self
                    .sessions
                    .iter()
                    .find(|row| row.id == s.source)
                    .ok_or_else(|| anyhow::anyhow!("Choose a source task"))?;
                store.create(&CreateScheduleInput {
                    name,
                    prompt,
                    trigger,
                    target: s.target.into(),
                    source_session_id: source.id.clone(),
                    agent_id: source.agent_id.clone(),
                    cwd: source.cwd.clone(),
                    notification_policy: Some(s.notification.into()),
                })?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.notice = Some(
                    self.tr(
                        if self.scheduler.editing.is_some() {
                            "Schedule updated"
                        } else {
                            "Schedule created"
                        },
                        if self.scheduler.editing.is_some() {
                            "定时任务已更新"
                        } else {
                            "定时任务已创建"
                        },
                    )
                    .into(),
                );
                self.scheduler.form_open = false;
                self.scheduler.refresh();
            }
            Err(e) => self.scheduler.error = Some(format!("Couldn't save schedule: {e:#}")),
        }
        cx.notify();
    }
    pub(super) fn render_schedules(&self, cx: &Context<Self>) -> Div {
        let s = &self.scheduler;
        let mut page = div().w_full().max_w(px(920.)).mx_auto().px_6().py_6();
        let mut actions = div().flex().items_center().gap_2().child(
            self.button("schedule-refresh", self.tr("Refresh", "刷新"))
                .on_click(cx.listener(|s, _, _, cx| {
                    s.scheduler.refresh();
                    s.refresh();
                    cx.notify()
                })),
        );
        actions = actions.child(
            self.button("schedule-new", self.tr("New schedule", "新建定时任务"))
                .bg(self.theme.fg)
                .text_color(self.theme.bg)
                .when(self.sessions.is_empty(), |d| d.opacity(0.4))
                .on_click(cx.listener(|s, _, w, cx| {
                    if !s.sessions.is_empty() {
                        s.edit_schedule(None, w, cx)
                    }
                })),
        );
        page=page.child(div().flex().items_start().justify_between().gap_3().child(div().flex_1().child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(self.tr("Scheduled","定时任务"))).child(div().mt_2().text_size(px(12.)).line_height(px(20.)).text_color(self.theme.muted).child(self.tr("Run any harness later, once or on a recurring schedule. Local tasks run while OpenMA Desktop is open.","让任意 harness 在稍后执行一次或周期执行。本地任务会在 OpenMA Desktop 运行时触发。")))).child(actions));
        let mut tabs = div().mt_6().flex().gap_5();
        for (id, en, zh) in [
            ("all", "All", "全部"),
            ("active", "Active", "运行中"),
            ("paused", "Paused", "已暂停"),
        ] {
            tabs = tabs.child(
                self.button(format!("schedule-tab-{id}"), self.tr(en, zh))
                    .rounded_none()
                    .px_0()
                    .pb_2()
                    .text_size(px(13.))
                    .when(s.tab == id, |d| {
                        d.border_b_1()
                            .border_color(self.theme.fg)
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.scheduler.tab = id;
                        cx.notify()
                    })),
            );
        }
        page = page.child(tabs);
        if let Some(error) = &s.error {
            page = page.child(
                div()
                    .my_3()
                    .text_size(px(12.))
                    .text_color(self.theme.danger)
                    .child(error.clone()),
            );
        }
        if s.form_open {
            page = page.child(self.schedule_form(cx));
        }
        let rows = s
            .rows
            .iter()
            .filter(|row| row.status != "completed" && (s.tab == "all" || row.status == s.tab))
            .collect::<Vec<_>>();
        if rows.is_empty() {
            page=page.child(div().min_h(px(160.)).flex().flex_col().items_center().justify_center().gap_2().text_center().child(icon("schedule.svg",20.).text_color(self.theme.muted)).child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).child(self.tr("No schedules yet","还没有定时任务"))).child(div().text_size(px(11.)).text_color(self.theme.muted).child(if self.sessions.is_empty(){self.tr("Start a task first so a schedule has a harness and project to run with.","请先开始一个 task，以便定时任务获得要使用的 harness 和项目。")}else{self.tr("Create one here, or ask any harness to schedule work from a task.","可以在这里创建，也可以让任意 harness 在 task 中创建。")})));
        }
        for row in rows {
            let id = row.id.clone();
            let source = row.source_session_id.clone();
            let expanded = s.expanded.as_deref() == Some(&id);
            let toggle = id.clone();
            let edit = id.clone();
            let pause = id.clone();
            let delete = id.clone();
            let name = row.name.clone();
            let paused = row.status != "active";
            let meta = schedule_meta(row, self.zh());
            let mut item = div().mt_2().child(
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .py_3()
                    .px_1()
                    .rounded_lg()
                    .child(
                        div()
                            .size(px(32.))
                            .rounded_full()
                            .bg(self.theme.panel)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("schedule.svg", 14.).text_color(self.theme.muted)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                self.button(format!("schedule-source-{id}"), row.name.clone())
                                    .px_0()
                                    .py_0()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        s.open_session(source.clone(), w, cx)
                                    })),
                            )
                            .child(
                                div()
                                    .id(ElementId::Name(format!("schedule-meta-{id}").into()))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.scheduler.expanded =
                                            if s.scheduler.expanded.as_deref() == Some(&toggle) {
                                                None
                                            } else {
                                                Some(toggle.clone())
                                            };
                                        cx.notify()
                                    }))
                                    .child(
                                        div()
                                            .mt_1()
                                            .text_size(px(11.))
                                            .text_color(self.theme.muted)
                                            .child(meta),
                                    )
                                    .child(
                                        div()
                                            .mt_1()
                                            .text_size(px(11.))
                                            .text_color(self.theme.subtle)
                                            .truncate()
                                            .child(row.prompt.clone()),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                self.button(format!("schedule-edit-{id}"), self.tr("Edit", "编辑"))
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        s.edit_schedule(Some(edit.clone()), w, cx)
                                    })),
                            )
                            .child(
                                self.button(
                                    format!("schedule-status-{id}"),
                                    if paused {
                                        self.tr("Resume", "继续")
                                    } else {
                                        self.tr("Pause", "暂停")
                                    },
                                )
                                .on_click(cx.listener(
                                    move |s, _, _, cx| {
                                        if let Some(store) = &s.scheduler.store {
                                            match store.update(&UpdateScheduleInput {
                                                id: pause.clone(),
                                                status: Some(
                                                    if paused { "active" } else { "paused" }.into(),
                                                ),
                                                ..Default::default()
                                            }) {
                                                Ok(_) => s.scheduler.refresh(),
                                                Err(e) => {
                                                    s.scheduler.error = Some(format!(
                                                        "Couldn't update schedule: {e:#}"
                                                    ))
                                                }
                                            }
                                        }
                                        cx.notify()
                                    },
                                )),
                            )
                            .child(
                                self.button(
                                    format!("schedule-delete-{id}"),
                                    self.tr("Remove", "移除"),
                                )
                                .on_click(cx.listener(
                                    move |s, _, _, cx| {
                                        s.scheduler.delete = Some((delete.clone(), name.clone()));
                                        cx.notify()
                                    },
                                )),
                            ),
                    ),
            );
            if expanded {
                let mut history = div()
                    .ml(px(44.))
                    .p_3()
                    .rounded_lg()
                    .bg(self.theme.panel)
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(self.theme.muted)
                            .child(self.tr("Recent runs", "最近运行")),
                    );
                match s.store.as_ref().map(|store| store.list_runs(&id)) {
                    Some(Ok(runs)) if !runs.is_empty() => {
                        for run in runs.iter().take(8) {
                            history = history.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .py_2()
                                    .text_size(px(10.))
                                    .border_b_1()
                                    .border_color(self.theme.border)
                                    .child(run.status.clone())
                                    .child(
                                        div()
                                            .text_color(self.theme.subtle)
                                            .child(format_date(run.started_at, self.zh())),
                                    )
                                    .when_some(run.error.clone(), |d, e| {
                                        d.child(
                                            div().flex_1().text_color(self.theme.danger).child(e),
                                        )
                                    })
                                    .when_some(run.session_id.clone(), |d, id| {
                                        d.child(
                                            div()
                                                .ml_auto()
                                                .font_family("Menlo")
                                                .text_color(self.theme.subtle)
                                                .child(id.chars().take(8).collect::<String>()),
                                        )
                                    }),
                            );
                        }
                    }
                    Some(Err(e)) => {
                        history = history.child(format!("Could not load run history: {e:#}"))
                    }
                    _ => {
                        history =
                            history.child(
                                div()
                                    .mt_2()
                                    .text_size(px(10.))
                                    .text_color(self.theme.subtle)
                                    .child(self.tr(
                                        "This schedule hasn't run yet.",
                                        "这个定时任务尚未运行。",
                                    )),
                            )
                    }
                }
                item = item.child(history);
            }
            page = page.child(item);
        }
        if let Some((id, name)) = &s.delete {
            let id = id.clone();
            page = page.child(
                div()
                    .p_4()
                    .mt_4()
                    .border_1()
                    .border_color(self.theme.border)
                    .rounded_lg()
                    .bg(self.theme.panel)
                    .child(if self.zh() {
                        format!("删除“{name}”及其运行记录？")
                    } else {
                        format!("Delete “{name}” and its run history?")
                    })
                    .child(
                        div()
                            .mt_3()
                            .flex()
                            .gap_2()
                            .child(
                                self.button("schedule-delete-cancel", self.tr("Cancel", "取消"))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.scheduler.delete = None;
                                        cx.notify()
                                    })),
                            )
                            .child(
                                self.button("schedule-delete-confirm", self.tr("Remove", "移除"))
                                    .text_color(self.theme.danger)
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if let Some(store) = &s.scheduler.store {
                                            match store.delete(&id) {
                                                Ok(()) => {
                                                    s.scheduler.delete = None;
                                                    s.scheduler.refresh()
                                                }
                                                Err(e) => {
                                                    s.scheduler.error = Some(format!(
                                                        "Couldn't delete schedule: {e:#}"
                                                    ))
                                                }
                                            }
                                        }
                                        cx.notify()
                                    })),
                            ),
                    ),
            );
        }
        div().flex_1().min_w_0().h_full().child(
            div()
                .id("schedules-scroll")
                .size_full()
                .overflow_y_scroll()
                .pt_6()
                .child(page),
        )
    }
    fn schedule_field(&self, label: &str, input: Entity<TextInput>, multiline: bool) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .mb_2()
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(label.to_string()),
            )
            .child(
                div()
                    .border_1()
                    .border_color(self.theme.border)
                    .rounded_lg()
                    .bg(self.theme.bg)
                    .px_2()
                    .py_1()
                    .min_h(px(if multiline { 80. } else { 32. }))
                    .child(input),
            )
    }
    fn schedule_select(
        &self,
        field: &'static str,
        label: &str,
        value: &str,
        options: Vec<(String, String)>,
        disabled: bool,
        cx: &Context<Self>,
    ) -> Div {
        let mut d = div()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .mb_2()
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(label.to_string()),
            )
            .child(
                self.button(format!("schedule-select-{field}"), format!("{value}  ⌄"))
                    .w_full()
                    .h(px(32.))
                    .border_1()
                    .border_color(self.theme.border)
                    .bg(self.theme.bg)
                    .when(disabled, |d| d.opacity(0.5))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !disabled {
                            s.scheduler.select = if s.scheduler.select == Some(field) {
                                None
                            } else {
                                Some(field)
                            };
                            cx.notify()
                        }
                    })),
            );
        if self.scheduler.select == Some(field) {
            let mut list = div()
                .id(ElementId::Name(
                    format!("schedule-select-options-{field}").into(),
                ))
                .max_h(px(160.))
                .overflow_y_scroll()
                .bg(self.theme.bg)
                .rounded_lg()
                .border_1()
                .border_color(self.theme.border);
            for (index, (id, label)) in options.into_iter().enumerate() {
                list = list.child(
                    self.row(format!("schedule-select-{field}-{index}"), label, false)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            match field {
                                "source" => s.scheduler.source = id.clone(),
                                "trigger" => {
                                    s.scheduler.trigger = match id.as_str() {
                                        "interval" => "interval",
                                        "cron" => "cron",
                                        "rrule" => "rrule",
                                        _ => "at",
                                    };
                                    let value = match s.scheduler.trigger {
                                        "interval" => "60".into(),
                                        "cron" => "0 9 * * 1-5".into(),
                                        "rrule" => {
                                            "FREQ=WEEKLY;BYDAY=MO;BYHOUR=9;BYMINUTE=0".into()
                                        }
                                        _ => next_local_hour(),
                                    };
                                    s.scheduler.when.update(cx, |i, cx| i.set_text(value, cx));
                                }
                                "target" => {
                                    s.scheduler.target = if id == "new_task" {
                                        "new_task"
                                    } else {
                                        "current_task"
                                    }
                                }
                                "notification" => {
                                    s.scheduler.notification = match id.as_str() {
                                        "never" => "never",
                                        "failures" => "failures",
                                        _ => "always",
                                    }
                                }
                                _ => {}
                            }
                            s.scheduler.select = None;
                            cx.notify()
                        })),
                );
            }
            d = d.child(list);
        }
        d
    }
    fn schedule_form(&self, cx: &Context<Self>) -> Div {
        let s = &self.scheduler;
        let source = self
            .sessions
            .iter()
            .find(|r| r.id == s.source)
            .map(|r| format!("{} · {}", r.title, r.agent_id))
            .unwrap_or(self.tr("Choose a task", "选择 task").into());
        let source_options = self
            .sessions
            .iter()
            .take(500)
            .map(|r| {
                (
                    r.id.clone(),
                    format!(
                        "{} · {}",
                        if r.title.is_empty() {
                            r.id.chars().take(8).collect::<String>()
                        } else {
                            r.title.clone()
                        },
                        r.agent_id
                    ),
                )
            })
            .collect();
        let trigger_options = vec![
            ("at".into(), self.tr("Once", "执行一次").into()),
            ("interval".into(), self.tr("Interval", "固定间隔").into()),
            ("cron".into(), "Cron".into()),
            ("rrule".into(), "RRULE".into()),
        ];
        let trigger_label = match s.trigger {
            "interval" => self.tr("Interval", "固定间隔"),
            "cron" => "Cron",
            "rrule" => "RRULE",
            _ => self.tr("Once", "执行一次"),
        };
        let target_options = vec![
            (
                "current_task".into(),
                self.tr("Return to the current task", "回到当前 task")
                    .into(),
            ),
            (
                "new_task".into(),
                self.tr("Start a new task each run", "每次新建 task").into(),
            ),
        ];
        let notification_options = vec![
            ("always".into(), self.tr("Every run", "每次运行").into()),
            (
                "failures".into(),
                self.tr("Failures only", "仅失败时").into(),
            ),
            ("never".into(), self.tr("Never", "不通知").into()),
        ];
        let target = if s.target == "new_task" {
            self.tr("Start a new task each run", "每次新建 task")
        } else {
            self.tr("Return to the current task", "回到当前 task")
        };
        let notification = match s.notification {
            "failures" => self.tr("Failures only", "仅失败时"),
            "never" => self.tr("Never", "不通知"),
            _ => self.tr("Every run", "每次运行"),
        };
        let hint = match s.trigger {
            "interval" => self.tr("Minutes between runs.", "两次运行之间的分钟数。"),
            "cron" => self.tr(
                "Standard five-field cron: minute hour day month weekday.",
                "标准五段 cron：分钟 小时 日期 月份 星期。",
            ),
            "rrule" => self.tr(
                "RFC 5545 recurrence rule, with or without the RRULE: prefix.",
                "RFC 5545 recurrence rule，可带或不带 RRULE: 前缀。",
            ),
            _ => self.tr("Uses the timezone shown below.", "使用下方显示的时区。"),
        };
        let mut form=div().mt_5().rounded_xl().bg(self.theme.panel).p_5().flex().flex_col().gap_4().child(div().flex().justify_between().child(div().child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).child(if s.editing.is_some(){self.tr("Edit schedule","编辑定时任务")}else{self.tr("Create schedule","新建定时任务")})).child(div().mt_1().text_size(px(10.)).text_color(self.theme.subtle).child(self.tr("The selected task supplies the harness, project, and execution context.","所选 task 会提供 harness、项目目录和执行上下文。")))).child(self.button("schedule-form-close",self.tr("Cancel","取消")).on_click(cx.listener(|s,_,_,cx|{s.scheduler.form_open=false;cx.notify()}))))
   .child(div().flex().gap_4().child(self.schedule_field(self.tr("Name","名称"),s.name.clone(),false)).child(self.schedule_select("source",self.tr("Source task","来源 task"),&source,source_options,s.editing.is_some(),cx)))
   .child(self.schedule_field(self.tr("Task instructions","任务指令"),s.prompt.clone(),true))
   .child(div().flex().gap_4().child(self.schedule_select("trigger",self.tr("Schedule type","调度类型"),trigger_label,trigger_options,false,cx)).child(self.schedule_field(self.tr("When","执行时间"),s.when.clone(),false).child(div().mt_1().text_size(px(9.)).text_color(self.theme.subtle).child(hint))));
        if s.trigger != "interval" {
            form = form.child(self.schedule_field(
                self.tr("Timezone", "时区"),
                s.timezone.clone(),
                false,
            ));
        }
        form = form.child(
            div()
                .flex()
                .gap_4()
                .child(self.schedule_select(
                    "target",
                    self.tr("Run destination", "执行目标"),
                    target,
                    target_options,
                    false,
                    cx,
                ))
                .child(self.schedule_select(
                    "notification",
                    self.tr("Notifications", "通知"),
                    notification,
                    notification_options,
                    false,
                    cx,
                )),
        );
        let disabled = s.name.read(cx).text().trim().is_empty()
            || s.prompt.read(cx).text().trim().is_empty()
            || (s.editing.is_none() && s.source.is_empty());
        form.child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    self.button("schedule-cancel", self.tr("Cancel", "取消"))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.scheduler.form_open = false;
                            cx.notify()
                        })),
                )
                .child(
                    self.button(
                        "schedule-save",
                        if s.editing.is_some() {
                            self.tr("Save", "保存")
                        } else {
                            self.tr("Create schedule", "创建定时任务")
                        },
                    )
                    .bg(self.theme.fg)
                    .text_color(self.theme.bg)
                    .when(disabled, |d| d.opacity(0.4))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !disabled {
                            s.save_schedule(cx)
                        }
                    })),
                ),
        )
    }
}
fn next_local_hour() -> String {
    (chrono::Local::now() + chrono::Duration::hours(1))
        .with_minute(0)
        .unwrap()
        .with_second(0)
        .unwrap()
        .format("%Y-%m-%dT%H:%M")
        .to_string()
}
fn local_timezone() -> String {
    std::env::var("TZ")
        .ok()
        .or_else(|| {
            std::fs::read_link("/etc/localtime").ok().and_then(|p| {
                p.to_str()
                    .and_then(|s| s.split("zoneinfo/").nth(1).map(str::to_owned))
            })
        })
        .unwrap_or_else(|| "UTC".into())
}
fn build_trigger(kind: &str, value: &str, timezone: &str) -> anyhow::Result<ScheduleTrigger> {
    Ok(match kind {
        "interval" => {
            let minutes: f64 = value
                .parse()
                .map_err(|_| anyhow::anyhow!("Interval must be greater than zero"))?;
            if !minutes.is_finite() || minutes <= 0. {
                anyhow::bail!("Interval must be greater than zero")
            }
            ScheduleTrigger::Interval {
                every_ms: (minutes * 60_000.) as i64,
            }
        }
        "cron" => ScheduleTrigger::Cron {
            expression: value.trim().into(),
            timezone: timezone.into(),
        },
        "rrule" => ScheduleTrigger::Rrule {
            rule: value.trim().into(),
            timezone: timezone.into(),
        },
        _ => {
            let naive = chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M")
                .map_err(|_| anyhow::anyhow!("Choose a valid date and time"))?;
            let tz: chrono_tz::Tz = timezone.parse()?;
            let target = naive.and_utc().timestamp_millis();
            let mut instant = target;
            for _ in 0..3 {
                let observed = tz
                    .timestamp_millis_opt(instant)
                    .single()
                    .ok_or_else(|| anyhow::anyhow!("Choose a valid date and time"))?
                    .naive_local()
                    .and_utc()
                    .timestamp_millis();
                let correction = target - observed;
                instant += correction;
                if correction == 0 {
                    break;
                }
            }
            ScheduleTrigger::At {
                at: chrono::DateTime::from_timestamp_millis(instant)
                    .unwrap()
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            }
        }
    })
}
fn format_date(at: i64, zh: bool) -> String {
    chrono::DateTime::from_timestamp_millis(at)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format(if zh {
                    "%Y年%m月%d日 %H:%M"
                } else {
                    "%b %e, %Y, %I:%M %p"
                })
                .to_string()
        })
        .unwrap_or_default()
}
fn schedule_meta(row: &ScheduleInfo, zh: bool) -> String {
    let frequency = match &row.trigger {
        ScheduleTrigger::At { at } => chrono::DateTime::parse_from_rfc3339(at)
            .map(|d| format_date(d.timestamp_millis(), zh))
            .unwrap_or(at.clone()),
        ScheduleTrigger::Interval { every_ms } => {
            let minutes = ((*every_ms as f64 / 60_000.).round() as i64).max(1);
            if minutes == 1 {
                if zh {
                    "每分钟".into()
                } else {
                    "Every minute".into()
                }
            } else if minutes % 60 == 0 {
                let hours = minutes / 60;
                if hours == 1 {
                    if zh {
                        "每小时".into()
                    } else {
                        "Every hour".into()
                    }
                } else if zh {
                    format!("每 {hours} 小时")
                } else {
                    format!("Every {hours} hours")
                }
            } else if zh {
                format!("每 {minutes} 分钟")
            } else {
                format!("Every {minutes} minutes")
            }
        }
        ScheduleTrigger::Cron { expression, .. } => format!("cron {expression}"),
        ScheduleTrigger::Rrule { rule, .. } => {
            let raw = if rule
                .get(..6)
                .is_some_and(|s| s.eq_ignore_ascii_case("RRULE:"))
            {
                &rule[6..]
            } else {
                rule
            };
            let parts = raw
                .split(';')
                .filter_map(|p| p.split_once('='))
                .map(|(k, v)| (k.to_uppercase(), v))
                .collect::<HashMap<_, _>>();
            let daily = parts.get("FREQ") == Some(&"DAILY");
            let time = parts
                .get("BYHOUR")
                .and_then(|h| h.split(',').next())
                .and_then(|h| h.parse::<u32>().ok())
                .zip(
                    parts
                        .get("BYMINUTE")
                        .unwrap_or(&"0")
                        .split(',')
                        .next()
                        .and_then(|m| m.parse::<u32>().ok()),
                )
                .and_then(|(h, m)| chrono::NaiveTime::from_hms_opt(h, m, 0));
            if daily && time.is_some() {
                let t = time.unwrap();
                if zh {
                    format!("每天 {}", t.format("%H:%M"))
                } else {
                    format!("Daily at {}", t.format("%-I:%M %p"))
                }
            } else {
                raw.into()
            }
        }
    };
    let Some(next) = row.next_run_at else {
        return frequency;
    };
    let delta = next - chrono::Utc::now().timestamp_millis();
    let next = if delta <= 0 {
        if zh {
            "即将运行".into()
        } else {
            "Due now".into()
        }
    } else {
        let minutes = ((delta as f64 / 60_000.).round() as i64).max(1);
        let (n, en, cn) = if minutes < 60 {
            (minutes, "minute", "分钟")
        } else {
            let hours = (minutes as f64 / 60.).round() as i64;
            if hours < 48 {
                (hours, "hour", "小时")
            } else {
                ((hours as f64 / 24.).round() as i64, "day", "天")
            }
        };
        if zh {
            format!("{n} {cn}后运行")
        } else {
            format!("Next run in {n} {en}{}", if n == 1 { "" } else { "s" })
        }
    };
    format!("{frequency} · {next}")
}
impl ScheduleState {
    pub(super) fn invalidate_archive_cache(&mut self){self.last_success=None;}
    pub(super) fn archive_names(&mut self,ids:&[String])->Vec<String> {
        if super::archive_dialog::probe_due(self.last_success.map(|at|at.elapsed())) {
            if let Some(Ok(rows))=self.store.as_ref().map(|store|store.list()) {self.rows=rows;self.last_refresh=Instant::now();self.last_success=Some(Instant::now());}
        }
        super::archive_dialog::live_names(&self.rows,ids)
    }
    pub fn has_live(&self, session: &str) -> bool {
        self.rows
            .iter()
            .any(|s| s.source_session_id == session && s.status != "completed")
    }
    pub fn archive_description(&self, session: &str, zh: bool) -> String {
        let names = self
            .rows
            .iter()
            .filter(|s| s.source_session_id == session && s.status != "completed")
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>();
        let multiple = names.len() > 1;
        let names = names.join(if zh { "、" } else { ", " });
        if zh {
            format!("此对话有进行中的定时任务，{names}。归档后会同时删除这些任务，并停止后续运行。")
        } else {
            format!(
                "This chat has active scheduled task{}, {names}. Archiving will also remove {} and stop future runs.",
                if multiple { "s" } else { "" },
                if multiple { "these tasks" } else { "this task" }
            )
        }
    }
    pub fn cleanup(&mut self, session: &str) {
        if let Some(store) = &self.store {
            if let Err(e) = store.delete_by_source_session(session) {
                self.error = Some(format!("Could not remove schedules: {e:#}"));
            }
        }
        self.refresh();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn schedule_timezone_input_matches_source() {
        let input = build_trigger("at", "2026-11-06T09:00", "America/Los_Angeles").unwrap();
        assert_eq!(
            serde_json::to_value(input).unwrap(),
            json!({"type":"at","at":"2026-11-06T17:00:00.000Z"})
        );
        let input = build_trigger("at", "2026-03-08T02:30", "America/New_York").unwrap();
        assert_eq!(
            serde_json::to_value(input).unwrap(),
            json!({"type":"at","at":"2026-03-08T07:30:00.000Z"})
        );
    }
    #[::core::prelude::v1::test]
    fn schedule_interval_and_cron_preserve_input() {
        assert_eq!(
            build_trigger("interval", "1.5", "").unwrap(),
            ScheduleTrigger::Interval { every_ms: 90_000 }
        );
        assert!(build_trigger("interval", "NaN", "").is_err());
        assert!(build_trigger("interval", "0", "").is_err());
        assert_eq!(
            build_trigger("cron", " 0 9 * * 1-5 ", "Asia/Shanghai").unwrap(),
            ScheduleTrigger::Cron {
                expression: "0 9 * * 1-5".into(),
                timezone: "Asia/Shanghai".into()
            }
        );
    }
}
