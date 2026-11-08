//! CommandPalette.tsx: debounced local+scoped remote FTS, MRU and keyboard actions.
use super::*;
use std::{sync::mpsc, time::Instant};
#[derive(Clone)]
struct Entry {
    group: &'static str,
    label: String,
    icon: &'static str,
    action: SearchAction,
    detail: Option<Value>,
    value: String,
}
#[derive(Clone)]
enum SearchAction {
    Session(String, Option<Value>),
    New,
    Home,
    Theme,
    Settings,
}
pub(super) struct SearchState {
    recent: Vec<String>,
    query: String,
    selected: usize,
    generation: u64,
    due: Option<Instant>,
    hits: Vec<Value>,
    tx: mpsc::Sender<(u64, Vec<Value>)>,
    rx: mpsc::Receiver<(u64, Vec<Value>)>,
    pub jump: Option<SearchJump>,
}
pub(super) struct SearchJump {
    pub session: String,
    pub turn: String,
    pub anchor: ScrollAnchor,
    pub pending: bool,
    pub seq: i64,
    pub ts: i64,
    pub query: String,
    pub after_frame: usize,
    pub highlighted_at: Option<Instant>,
}
impl SearchState {
    pub fn new(root: &std::path::Path) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            recent: std::fs::read(root.join("backchat-recent-sessions.json"))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default(),
            query: String::new(),
            selected: 0,
            generation: 0,
            due: None,
            hits: vec![],
            tx,
            rx,
            jump: None,
        }
    }
}
impl Backchat {
    pub(super) fn toggle_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.popup, Some(Popup::Search)) {
            self.close_search(w, cx);
            return;
        }
        self.search_ui.query.clear();
        self.search_ui.hits.clear();
        self.search_ui.selected = 0;
        self.search_ui.generation += 1;
        self.search.update(cx, |i, cx| {
            i.completion_active = true;
            i.tab_completion = false;
            i.placeholder = "Search chats, messages, actions…".into();
            i.set_text("", cx)
        });
        self.popup = Some(Popup::Search);
        w.focus(&self.search.read(cx).focus);
        cx.notify()
    }
    fn close_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        self.search_ui.query.clear();
        self.search_ui.hits.clear();
        self.search_ui.due = None;
        self.search_ui.generation += 1;
        self.search.update(cx, |i, cx| i.set_text("", cx));
        w.focus(&self.input.read(cx).focus);
        cx.notify()
    }
    pub(super) fn search_input(
        &mut self,
        event: &InputEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Changed(query) => {
                self.search_ui.query = query.clone();
                self.search_ui.generation += 1;
                self.search_ui.selected = 0;
                self.search_ui.hits.clear();
                self.search_ui.due = (query.trim().chars().count() >= 2)
                    .then(|| Instant::now() + Duration::from_millis(120));
            }
            InputEvent::Navigate(delta) => {
                let count = self.search_entries().len();
                if count > 0 {
                    self.search_ui.selected = (self.search_ui.selected as isize + delta)
                        .rem_euclid(count as isize)
                        as usize;
                }
            }
            InputEvent::Submit { .. } | InputEvent::Complete => {
                if let Some(entry) = self.search_entries().get(self.search_ui.selected).cloned() {
                    self.activate_search(entry.action, w, cx);
                }
            }
            InputEvent::Escape => self.close_search(w, cx),
            _ => {}
        }
        cx.notify()
    }
    pub(super) fn poll_search(&mut self, cx: &mut Context<Self>) {
        self.resolve_history_search_jump(cx);
        if let Some(jump) = self.search_ui.jump.as_mut() {
            if let Some(started) = jump.highlighted_at {
                if started.elapsed() >= Duration::from_millis(1800) { jump.highlighted_at = None; }
                cx.notify();
            }
        }
        if self.search_ui.due.is_some_and(|due| Instant::now() >= due) {
            self.search_ui.due = None;
            let query = self.search_ui.query.clone();
            let generation = self.search_ui.generation;
            let root = self.root.clone();
            let remote = self.openma.tasks.clone();
            let tx = self.search_ui.tx.clone();
            std::thread::spawn(move || {
                let mut rows = SessionStore::open(root.join("sessions.db"))
                    .and_then(|s| s.search_messages(&query, 12))
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|h| serde_json::to_value(h).ok())
                    .collect::<Vec<_>>();
                if let Some(tasks) = remote {
                    for hit in tasks.search(&query, 12).unwrap_or_default() {
                        let task = &hit["task"];
                        rows.push(json!({"session_id":task["id"],"session_title":task["title"],"agent_id":task["target"]["agentId"],"seq":hit["seq"],"ts":hit["ts"],"type":hit["type"],"snippet":hit["snippet"],"openma":task}));
                    }
                }
                rows.sort_by_key(|r| std::cmp::Reverse(r["ts"].as_i64().unwrap_or_default()));
                rows.truncate(12);
                let _ = tx.send((generation, rows));
            });
        }
        while let Ok((generation, rows)) = self.search_ui.rx.try_recv() {
            if generation == self.search_ui.generation {
                self.search_ui.hits = rows;
                self.search_ui.selected = self
                    .search_ui
                    .selected
                    .min(self.search_entries().len().saturating_sub(1));
                cx.notify()
            }
        }
    }
    fn search_sessions(&self) -> Vec<(String, String)> {
        let mut rows = self
            .sessions
            .iter()
            .map(|s| (s.id.clone(), plain_title(&s.title)))
            .collect::<Vec<_>>();
        for task in self
            .openma
            .rows
            .iter()
            .filter(|r| r["archivedAt"].is_null())
        {
            if let Some(id) = task["id"].as_str() {
                if !rows.iter().any(|r| r.0 == id) {
                    rows.push((
                        id.into(),
                        plain_title(task["title"].as_str().unwrap_or("New chat")),
                    ));
                }
            }
        }
        rows
    }
    fn search_entries(&self) -> Vec<Entry> {
        let q = &self.search_ui.query;
        let mut out = vec![];
        let sessions = self.search_sessions();
        if q.trim().chars().count() >= 2 {
            for hit in &self.search_ui.hits {
                let id = hit["session_id"].as_str().unwrap_or("").to_owned();
                let title = hit["session_title"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| id.chars().take(12).collect());
                out.push(Entry {
                    group: "Matches",
                    label: title,
                    icon: "chat.svg",
                    action: SearchAction::Session(id, Some(hit.clone())),
                    detail: Some(hit.clone()),
                    value: String::new(),
                })
            }
        } else if q.is_empty() {
            for id in &self.search_ui.recent {
                if let Some((id, title)) = sessions.iter().find(|r| &r.0 == id) {
                    out.push(Entry {
                        group: "Recent",
                        label: title.clone(),
                        icon: "schedule.svg",
                        action: SearchAction::Session(id.clone(), None),
                        detail: None,
                        value: format!("recent-{id} {title}"),
                    });
                    if out.len() == 5 {
                        break;
                    }
                }
            }
        }
        for (group, label, icon, action, value) in [
            (
                "Actions",
                "New chat",
                "compose.svg",
                SearchAction::New,
                "action-new-chat",
            ),
            (
                "Actions",
                if self.theme.dark {
                    "Switch to light mode"
                } else {
                    "Switch to dark mode"
                },
                if self.theme.dark {
                    "sun.svg"
                } else {
                    "moon-star.svg"
                },
                SearchAction::Theme,
                "action-toggle-theme",
            ),
            (
                "Navigate",
                "Home",
                "openma-logo.svg",
                SearchAction::Home,
                "nav-home",
            ),
            (
                "Navigate",
                "Settings",
                "settings.svg",
                SearchAction::Settings,
                "nav-settings",
            ),
        ] {
            out.push(Entry {
                group,
                label: label.into(),
                icon,
                action,
                detail: None,
                value: value.into(),
            });
        }
        if q.is_empty() {
            for (id, title) in sessions
                .into_iter()
                .filter(|r| !self.search_ui.recent.contains(&r.0))
                .take(8)
            {
                out.push(Entry {
                    group: "All chats",
                    label: title.clone(),
                    icon: "chat.svg",
                    action: SearchAction::Session(id.clone(), None),
                    detail: None,
                    value: format!("all-{id} {title}"),
                });
            }
        }
        if !q.is_empty() && q.chars().count() < 2 {
            out.retain(|e| e.value.to_lowercase().contains(&q.to_lowercase()));
        }
        out
    }
    pub(super) fn remember_session(&mut self, id: &str) {
        self.search_ui.recent.retain(|v| v != id);
        self.search_ui.recent.insert(0, id.to_owned());
        self.search_ui.recent.truncate(10);
        if let Ok(bytes) = serde_json::to_vec(&self.search_ui.recent) {
            let _ = std::fs::write(self.root.join("backchat-recent-sessions.json"), bytes);
        }
    }
    fn activate_search(&mut self, action: SearchAction, w: &mut Window, cx: &mut Context<Self>) {
        let query = self.search_ui.query.clone();
        self.close_search(w, cx);
        match action {
            SearchAction::New | SearchAction::Home => self.new_chat(w, cx),
            SearchAction::Theme => {
                let mode = if self.config["appearance"]["theme"] == "dark" {
                    "light"
                } else {
                    "dark"
                };
                self.setting("appearance", "theme", json!(mode), cx)
            }
            SearchAction::Settings => {
                self.previous_page = self.page.clone();
                self.page = Page::Settings("activity".into());
            }
            SearchAction::Session(id, hit) => {
                if self.openma.rows.iter().any(|r| r["id"] == id)
                    || hit.as_ref().is_some_and(|h| h["openma"].is_object())
                {
                    self.open_remote_task(id.clone(), w, cx);
                } else {
                    self.open_session(id.clone(), w, cx);
                    if let Some(hit) = hit.filter(|h| h["seq"].as_i64().unwrap_or_default() > 0) {
                        self.history_user_scroll(cx);
                        self.search_ui.jump = Some(SearchJump {
                                session: id.clone(),
                                turn: String::new(),
                                anchor: ScrollAnchor::for_handle(self.scroll.clone()),
                                pending: true,
                                seq: hit["seq"].as_i64().unwrap(),
                                ts: hit["ts"].as_i64().unwrap_or_default(),
                                query: query.clone(),
                                after_frame: self.history_ui.geometry.borrow().frame,
                                highlighted_at: None,
                        });
                    }
                }
                self.remember_session(&id);
            }
        }
        cx.notify()
    }
    fn resolve_history_search_jump(&mut self,cx:&mut Context<Self>) {
        let Some(jump)=self.search_ui.jump.as_ref().filter(|j|j.pending&&j.turn.is_empty()&&j.session==self.active)else{return};
        if let Some(page)=self.history_ui.pages.get(&jump.session) {
            if page.loading || page.error.is_some() {return;}
            if page.has_more&&page.rows.first().is_some_and(|r|r.seq>jump.seq) {
                self.request_older_history(cx);return;
            }
        }
        let Some(chat)=self.chats.get(&jump.session).filter(|c|c.history_loaded)else{return};
        let needle=jump.query.to_lowercase();
        let users=chat.messages.iter().filter(|m|m.kind=="user").collect::<Vec<_>>();
        let candidates=users.iter().copied().filter(|m|!needle.is_empty()&&(m.text.to_lowercase().contains(&needle)
            ||chat.messages.iter().any(|p|p.kind=="projection"&&p.key==m.key&&p.detail["assistantText"].as_str().is_some_and(|text|text.to_lowercase().contains(&needle))))).collect::<Vec<_>>();
        let pool=if candidates.is_empty(){users}else{candidates};
        if let Some(row)=pool.into_iter().min_by_key(|m|chat.turn_meta.get(&m.key).map_or(0,|t|t.started).abs_diff(jump.ts)) {
            let key=row.key.clone();let jump=self.search_ui.jump.as_mut().unwrap();jump.turn=key;
            jump.after_frame=self.history_ui.geometry.borrow().frame;cx.notify();
        } else {self.search_ui.jump=None;}
    }
    pub(super) fn search_turn_highlight(&self, session:&str, turn:&str)->Option<f32> {
        let jump=self.search_ui.jump.as_ref().filter(|j|j.session==session&&j.turn==turn)?;
        let elapsed=jump.highlighted_at?.elapsed().as_secs_f32();
        if elapsed>=1.8 {return None;}
        let t=(elapsed/0.32).min(1.);
        // CSS ease-out is cubic-bezier(0,0,.58,1), not a quadratic curve.
        let (mut lo,mut hi)=(0f32,1f32);
        for _ in 0..16 {let u=(lo+hi)/2.;let x=3.*(1.-u)*u*u*0.58+u*u*u;if x<t {lo=u;}else{hi=u;}}
        let u=(lo+hi)/2.;Some(3.*(1.-u)*u*u+u*u*u)
    }
    pub(super) fn render_search(&self, cx: &Context<Self>) -> AnyElement {
        let l = self.layout();
        let t = self.theme;
        let entries = self.search_entries();
        let mut list = div()
            .id("command-results")
            .overflow_y_scroll()
            .max_h(px(self.viewport_height * 0.6))
            .p(px(l.px(4.)))
            .flex()
            .flex_col();
        let mut last = "";
        for (index, entry) in entries.iter().enumerate() {
            if entry.group != last {
                last = entry.group;
                list = list.child(
                    div()
                        .px(px(l.px(8.)))
                        .pt(px(l.px(8.)))
                        .pb(px(l.px(4.)))
                        .text_size(px(l.px(11.)))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text.subtle)
                        .child(entry.group.to_uppercase()),
                );
            }
            let action = entry.action.clone();
            let mut content = div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(entry.label.clone()));
            if let Some(hit) = &entry.detail {
                if let Some(task) = hit.get("openma") {
                    content = content.child(
                        div()
                            .truncate()
                            .text_size(px(l.px(11.)))
                            .text_color(t.text.subtle)
                            .child(format!(
                                "{} · {}",
                                task["target"]["runtimeName"].as_str().unwrap_or(""),
                                task["target"]["environmentName"].as_str().unwrap_or("")
                            )),
                    );
                }
                content = content.child(
                    div()
                        .truncate()
                        .text_size(px(l.px(11.)))
                        .text_color(t.text.muted)
                        .child(snippet(hit["snippet"].as_str().unwrap_or(""), t)),
                );
            }
            list = list.child(
                div()
                    .id(("command-entry", index))
                    .flex()
                    .items_center()
                    .gap(px(l.px(8.)))
                    .px(px(l.px(8.)))
                    .py(px(l.px(6.)))
                    .rounded(px(l.control.radius))
                    .text_size(px(l.type_scale.body))
                    .line_height(px(l.type_scale.ui_leading))
                    .text_color(t.text.primary)
                    .when(index == self.search_ui.selected, |d| d.bg(t.surface.panel))
                    .cursor_pointer()
                    .hover(|d| d.bg(t.surface.panel))
                    .child(
                        div()
                            .size(px(l.px(16.)))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(entry.icon, l.control.icon).text_color(t.text.subtle)),
                    )
                    .child(content)
                    .when_some(entry.detail.as_ref(), |d, hit| {
                        d.child(
                            div()
                                .text_size(px(l.px(11.)))
                                .font_family("Menlo")
                                .text_color(t.text.subtle)
                                .child(match hit["type"].as_str().unwrap_or("") {
                                    "title" => "TITLE",
                                    "user_prompt" | "user.message" => "YOU",
                                    _ => "AGENT",
                                }),
                        )
                    })
                    .on_mouse_move(cx.listener(move |s, _, _, cx| {
                        if s.search_ui.selected != index {
                            s.search_ui.selected = index;
                            cx.notify()
                        }
                    }))
                    .on_click(
                        cx.listener(move |s, _, w, cx| s.activate_search(action.clone(), w, cx)),
                    ),
            );
        }
        if entries.is_empty() {
            list = list.child(
                div()
                    .py(px(l.px(24.)))
                    .text_center()
                    .text_size(px(l.type_scale.caption))
                    .text_color(t.text.muted)
                    .child("No results."),
            );
        }
        let mut overlay = t.surface.overlay;
        overlay.a = 0.4;
        div()
            .absolute()
            .inset_0()
            .bg(overlay)
            .flex()
            .justify_center()
            .items_start()
            .pt(px(self.viewport_height * 0.18))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| s.close_search(w, cx)),
            )
            .child(
                div()
                    .w(px(l.px(576.)))
                    .max_w(relative(0.95))
                    .max_h(px(self.viewport_height * 0.82 - l.px(16.)))
                    .flex()
                    .flex_col()
                    .bg(t.bg)
                    .border_1()
                    .border_color(t.border)
                    .rounded(px(l.px(12.)))
                    .shadow_lg()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .m(px(l.px(4.)))
                            .px(px(l.px(8.)))
                            .flex()
                            .items_center()
                            .gap(px(l.px(8.)))
                            .child(icon("search.svg", l.control.icon).text_color(t.text.subtle))
                            .child(div().flex_1().min_w_0().child(self.search.clone()))
                            .child(
                                div()
                                    .rounded_sm()
                                    .px(px(l.px(6.)))
                                    .bg(t.panel)
                                    .text_size(px(l.px(11.)))
                                    .font_family("Menlo")
                                    .text_color(t.text.subtle)
                                    .child("esc"),
                            ),
                    )
                    .child(list)
                    .child(
                        div()
                            .border_t_1()
                            .border_color(t.border)
                            .py(px(l.px(6.)))
                            .px(px(l.px(12.)))
                            .text_size(px(l.type_scale.caption))
                            .text_color(t.text.subtle)
                            .flex()
                            .justify_end()
                            .child("↵  to open   ·   ↑↓  to navigate"),
                    ),
            )
            .into_any_element()
    }
}
fn plain_title(text: &str) -> String {
    use pulldown_cmark::{Event, Parser};
    Parser::new(text)
        .filter_map(|e| match e {
            Event::Text(t) | Event::Code(t) => Some(t.into_string()),
            Event::SoftBreak | Event::HardBreak => Some(" ".into()),
            _ => None,
        })
        .collect()
}
fn snippet(text: &str, theme: Theme) -> StyledText {
    let mut clean = String::new();
    let mut spans = vec![];
    let mut start = None;
    for c in text.chars() {
        if c == '\u{2068}' {
            start = Some(clean.len())
        } else if c == '\u{2069}' {
            if let Some(begin) = start.take() {
                let mut bg = theme.text.primary;
                bg.a = 0.1;
                spans.push((
                    begin..clean.len(),
                    HighlightStyle {
                        background_color: Some(bg),
                        color: Some(theme.text.primary),
                        ..Default::default()
                    },
                ));
            }
        } else {
            clean.push(c)
        }
    }
    StyledText::new(clean).with_highlights(spans)
}
