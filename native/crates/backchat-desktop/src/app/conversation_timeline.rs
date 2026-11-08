//! Source ConversationTimeline: main-view prompt ticks and delayed hover list.
use super::*;
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

struct SmoothScroll {
    session: String,
    from: Pixels,
    to: Pixels,
    started: Instant,
}
struct TimelineState {
    session: String,
    open: bool,
    rail_hover: bool,
    panel_hover: bool,
    close_at: Option<Instant>,
    active: Option<String>,
    panel_active: Option<String>,
    panel_scroll: ScrollHandle,
    scroll: Option<SmoothScroll>,
}
impl Default for TimelineState {
    fn default() -> Self {
        Self {
            session: String::new(),
            open: false,
            rail_hover: false,
            panel_hover: false,
            close_at: None,
            active: None,
            panel_active: None,
            panel_scroll: ScrollHandle::new(),
            scroll: None,
        }
    }
}
#[derive(Default)]
pub(super) struct ConversationTimeline {
    state: RefCell<TimelineState>,
}

fn tick_gap(count: usize) -> f32 {
    (280. / count.max(1) as f32).clamp(2., 8.)
}
fn active_turn(rows: &[(String, f32)], line: f32) -> Option<String> {
    let mut current = None;
    for (id, top) in rows {
        if *top <= line {
            current = Some(id.clone())
        } else {
            break;
        }
    }
    current.or_else(|| rows.first().map(|r| r.0.clone()))
}
impl Backchat {
    pub(super) fn cancel_transcript_scroll(&self) {
        self.conversation_timeline.state.borrow_mut().scroll = None;
    }
    /// Shared smooth-scroll path for source turn navigation and search results.
    pub(super) fn start_transcript_scroll(
        &mut self,
        session: &str,
        target: Pixels,
        animated: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(scroll) = self.transcript_scroll(session) else {
            return;
        };
        let target = target.clamp(-scroll.max_offset().height, px(0.));
        self.follow = false;
        if animated && !crate::startup_loader::reduced_motion() {
            self.conversation_timeline.state.borrow_mut().scroll = Some(SmoothScroll {
                session: session.to_owned(),
                from: scroll.offset().y,
                to: target,
                started: Instant::now(),
            });
        } else {
            self.cancel_transcript_scroll();
            scroll.set_offset(point(scroll.offset().x, target));
        }
        cx.notify();
    }
    fn timeline_jump(&mut self, id: &str, cx: &mut Context<Self>) {
        let session = self.active.clone();
        let Some(scroll) = self.transcript_scroll(&session) else {
            return;
        };
        let geometry = self
            .history_ui
            .geometry
            .borrow()
            .turns
            .get(&(session.clone(), id.to_string()))
            .cloned();
        let Some(row) = geometry else { return };
        let count = self
            .chats
            .get(&session)
            .map(|c| {
                c.messages
                    .iter()
                    .filter(|m| m.kind == "user" || m.kind == "control")
                    .count()
            })
            .unwrap_or(0);
        let current_top = row.bounds.top() + scroll.offset().y - row.scroll.y;
        let target = scroll.offset().y
            - (current_top - scroll.bounds().top() - if count > 16 { px(0.) } else { px(16.) });
        self.history_user_scroll(cx);
        self.start_transcript_scroll(&session, target, count <= 16, cx);
    }
    fn timeline_hover(&mut self, panel: bool, hover: bool, cx: &mut Context<Self>) {
        let mut state = self.conversation_timeline.state.borrow_mut();
        if panel { state.panel_hover=hover; } else { state.rail_hover=hover; }
        if state.rail_hover || state.panel_hover {
            state.open = true;
            state.close_at = None;
            state.panel_active = None;
        } else {
            state.close_at = Some(Instant::now() + Duration::from_millis(200));
        }
        cx.notify();
    }
    pub(super) fn poll_conversation_timeline(&mut self, cx: &mut Context<Self>) {
        let mut state = self.conversation_timeline.state.borrow_mut();
        let now = Instant::now();
        if state.close_at.is_some_and(|at| now >= at) {
            state.close_at = None;
            state.open = false;
            cx.notify();
        }
        if let Some(animation) = state.scroll.as_ref() {
            if self.transcript_scroll(&animation.session).is_none() {
                state.scroll = None;
                return;
            }
            let progress =
                (now.duration_since(animation.started).as_secs_f32() / 0.25).clamp(0., 1.);
            let eased = progress * progress * (3. - 2. * progress);
            if let Some(scroll) = self.transcript_scroll(&animation.session) {
                scroll.set_offset(point(
                    scroll.offset().x,
                    animation.from + (animation.to - animation.from) * eased,
                ));
                cx.notify();
            }
            if progress >= 1. {
                state.scroll = None;
            }
        }
    }
    /// Append to the window overlay layer, after the main viewport is rendered.
    /// The original side and pair surfaces intentionally do not show this rail.
    pub(super) fn render_conversation_timeline(&self, cx: &Context<Self>) -> Div {
        if self.page != Page::Chat || self.is_pair() {
            return div();
        }
        let session = &self.active;
        let Some(chat) = self.chats.get(session) else {
            return div();
        };
        let turns = chat
            .messages
            .iter()
            .filter(|m| {
                (m.kind == "user" || m.kind == "control") && !chat.queued_ids.contains(&m.key)
            })
            .collect::<Vec<_>>();
        let prompts = turns
            .iter()
            .filter(|m| !m.text.is_empty() && m.kind == "user")
            .collect::<Vec<_>>();
        if prompts.len() < 5 {
            return div();
        }
        let Some(scroll) = self.transcript_scroll(session) else {
            return div();
        };
        let viewport = scroll.bounds();
        if viewport.size.height <= px(0.) {
            return div();
        }
        let geometry = self.history_ui.geometry.borrow();
        let rows = turns
            .iter()
            .filter_map(|m| {
                geometry
                    .turns
                    .get(&(session.clone(), m.key.clone()))
                    .map(|r| {
                        (
                            m.key.clone(),
                            f32::from(r.bounds.top() + scroll.offset().y - r.scroll.y),
                        )
                    })
            })
            .collect::<Vec<_>>();
        let active = active_turn(
            &rows,
            f32::from(viewport.top() + viewport.size.height * 0.4),
        );
        drop(geometry);
        let (open, panel_scroll) = {
            let mut state = self.conversation_timeline.state.borrow_mut();
            if state.session != *session {
                let scroll = state.scroll.take();
                *state = TimelineState {
                    session: session.clone(),
                    scroll,
                    ..Default::default()
                };
            }
            state.active = active.clone();
            if state.open && state.panel_active != active {
                if let Some(index) = prompts.iter().position(|m| Some(&m.key) == active.as_ref()) {
                    state.panel_scroll.scroll_to_item(index);
                }
                state.panel_active = active.clone();
            }
            (state.open, state.panel_scroll.clone())
        };
        let gap = tick_gap(prompts.len());
        let max_height = self.viewport_height * 0.4;
        let ticks_height =
            (8. + prompts.len() as f32 * 2. + prompts.len().saturating_sub(1) as f32 * gap)
                .min(max_height);
        let panel_height = (10. + prompts.len() as f32 * 32.).min(max_height);
        let height = if open {
            ticks_height.max(panel_height)
        } else {
            ticks_height
        };
        let theme = self.theme;
        let mut ticks = div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(gap))
            .py_1()
            .pr_2()
            .max_h(px(max_height))
            .overflow_hidden()
            .opacity(if open { 0. } else { 1. });
        for (index, prompt) in prompts.iter().enumerate() {
            let id = prompt.key.clone();
            let selected = Some(&id) == active.as_ref();
            ticks = ticks.child(
                div()
                    .id(("conversation-tick", index))
                    .h(px(2.))
                    .w(px(if selected { 16. } else { 10. }))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(if selected {
                        theme.fg
                    } else {
                        theme.fg.opacity(0.2)
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |s, _, _, cx| s.timeline_jump(&id, cx))),
            );
        }
        let mut rail = div()
            .id("conversation-timeline")
            .absolute()
            .left(viewport.left() + px(12.))
            .top(viewport.top() + viewport.size.height / 2. - px(height / 2.))
            .flex()
            .items_center()
            .on_hover(cx.listener(|s, hover, _, cx| s.timeline_hover(false, *hover, cx)))
            .child(ticks);
        if open {
            let mut panel = div()
                .id("conversation-timeline-panel")
                .flex()
                .flex_col()
                .w(px(288.))
                .h(px(panel_height))
                .max_h(px(max_height))
                .ml_2()
                .rounded_xl()
                .border_1()
                .border_color(theme.border.opacity(0.6))
                .bg(theme.panel.opacity(0.95))
                .shadow_lg()
                .p_1()
                .overflow_y_scroll()
                .track_scroll(&panel_scroll)
                .on_hover(cx.listener(|s, hover, _, cx| s.timeline_hover(true, *hover, cx)))
                .occlude();
            for (index, prompt) in prompts.iter().enumerate() {
                let id = prompt.key.clone();
                let selected = Some(&id) == active.as_ref();
                panel = panel.child(
                    div()
                        .id(("conversation-timeline-row", index))
                        .w_full()
                        .min_w_0()
                        .h(px(32.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .rounded_lg()
                        .px(px(10.))
                        .py(px(6.))
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .text_color(if selected { theme.fg } else { theme.muted })
                        .when(selected, |d| d.bg(theme.fg.opacity(0.08)))
                        .hover(move |d| d.bg(theme.fg.opacity(0.05)).text_color(theme.fg))
                        .cursor_pointer()
                        .child(
                            div().min_w_0().truncate().child(
                                prompt
                                    .text
                                    .split_ascii_whitespace()
                                    .collect::<Vec<_>>()
                                    .join(" "),
                            ),
                        )
                        .on_click(cx.listener(move |s, _, _, cx| s.timeline_jump(&id, cx))),
                );
            }
            rail = rail.child(panel);
        }
        div().absolute().inset_0().child(rail)
    }
    pub(crate) fn conversation_timeline_test_snapshot(&self) -> Value {
        let state = self.conversation_timeline.state.borrow();
        json!({"session":state.session,"open":state.open,"railHover":state.rail_hover,"panelHover":state.panel_hover,"active":state.active,"panelOffset":f32::from(state.panel_scroll.offset().y),"animating":state.scroll.is_some()})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn source_tick_spacing_and_active_threshold() {
        assert_eq!(tick_gap(5), 8.);
        assert_eq!(tick_gap(40), 7.);
        assert_eq!(tick_gap(200), 2.);
        let rows = vec![
            ("first".into(), 100.),
            ("second".into(), 250.),
            ("third".into(), 500.),
        ];
        assert_eq!(active_turn(&rows, 0.).as_deref(), Some("first"));
        assert_eq!(active_turn(&rows, 250.).as_deref(), Some("second"));
        assert_eq!(active_turn(&rows, 499.).as_deref(), Some("second"));
    }
}
