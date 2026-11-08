//! Native counterpart of settings/Activity.tsx; queries the real local SQL store.
use super::*;
use backchat_core::activity;
use std::{sync::mpsc, time::Instant};
pub(super) struct ActivityState {
    path: PathBuf,
    tx: mpsc::Sender<Result<Value, String>>,
    rx: mpsc::Receiver<Result<Value, String>>,
    stats: Option<Value>,
    error: Option<String>,
    loading: bool,
    updated: Option<Instant>,
    metric: &'static str,
    was_visible: bool,
    heatmap_scroll: ScrollHandle,
    heatmap_label_overflow: f32,
}
impl ActivityState {
    pub fn new(root: &std::path::Path) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            path: root.join("sessions.db"),
            tx,
            rx,
            stats: None,
            error: None,
            loading: false,
            updated: None,
            metric: "turns",
            was_visible: false,
            heatmap_scroll: ScrollHandle::new(),
            heatmap_label_overflow: 0.,
        }
    }
    fn refresh(&mut self) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.error = None;
        let tx = self.tx.clone();
        let path = self.path.clone();
        std::thread::spawn(move || {
            let result = SessionStore::open(path)
                .and_then(|s| s.activity_stats(None, None))
                .map_err(|e| format!("Could not load activity: {e:#}"));
            let _ = tx.send(result);
        });
    }
}
struct ActivityTooltip {
    text: String,
    theme: Theme,
}
impl Render for ActivityTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(self.theme.surface.raised)
            .border_1()
            .border_color(self.theme.border)
            .text_size(px(11.))
            .text_color(self.theme.fg)
            .shadow_md()
            .child(self.text.clone())
    }
}
impl Backchat {
    pub(super) fn poll_activity(&mut self, cx: &mut Context<Self>) {
        let visible = matches!(&self.page,Page::Settings(key)if key=="activity");
        if visible
            && !self.activity.was_visible
            && self
                .activity
                .updated
                .is_none_or(|at| at.elapsed() > Duration::from_secs(30))
        {
            self.activity.refresh();
            cx.notify();
        }
        self.activity.was_visible = visible;
        while let Ok(result) = self.activity.rx.try_recv() {
            self.activity.loading = false;
            self.activity.updated = Some(Instant::now());
            match result {
                Ok(stats) => {
                    self.activity.stats = Some(stats);
                    self.activity.error = None
                }
                Err(error) => self.activity.error = Some(error),
            }
            cx.notify();
        }
    }
    fn activity_page_width(&self)->f32 {
        let l=self.layout();(self.viewport_width-if self.sidebar {l.shell.sidebar_footprint}else{0.}-l.shell.stage_inset-l.px(64.)).max(0.).min(l.px(800.))
    }
    pub(super) fn render_activity_settings(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let l = self.layout();
        let z = |n| px(l.px(n));
        let refresh = self
            .named_button("activity-refresh", "", self.tr("Refresh", "刷新"),self.activity.loading)
            .h(z(28.))
            .text_size(z(12.)).line_height(z(16.)).font_weight(FontWeight::MEDIUM).border_1().border_color(rgba(0))
            .gap(z(6.)).px(z(8.))
            .child(if self.activity.loading {crate::chat_animation::spinner("activity-refresh-spin",t.muted,l.px(14.))} else {icon("refresh.svg",l.px(14.)).into_any_element()})
            .child(self.tr("Refresh","刷新"))
            .when(self.activity.loading, |d| d.opacity(0.5).cursor_default())
            .on_click(cx.listener(|s, _, _, cx| {
                if s.activity.loading {return}
                s.activity.refresh();
                cx.notify()
            }));
        let header = div()
            .w_full()
            .flex_shrink_0()
            .flex()
            .justify_between()
            .items_start()
            .gap(z(16.))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .text_size(z(24.)).line_height(z(32.))
                            .letter_spacing(z(-0.48))
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.tr("Activity", "活动统计")),
                    )
                    .child(
                        div()
                            .mt(z(8.))
                            .text_size(z(12.))
                            .line_height(z(20.))
                            .text_color(t.muted)
                            .child(self.tr(
                                "A local-only view of your Backchat work across harnesses.",
                                "按智能体查看 Backchat 工作记录，所有统计仅保存在本机。",
                            )),
                    )
                    .child(
                        div()
                            .mt(z(4.)).mb(z(10./3.))
                            .flex()
                            .items_center()
                            .gap(z(6.))
                            .text_size(z(10.))
                            .text_color(t.subtle)
                            .child(icon("database.svg", l.px(12.)))
                            .child(self.tr("Stored on this device", "数据存储在此设备")),
                    ),
            )
            .child(refresh.flex_shrink_0());
        let panel = if let Some(stats) = &self.activity.stats {
            self.activity_panel(stats, cx)
        } else if self.activity.loading || self.activity.updated.is_none() {
            self.activity_loading()
        } else {
            div()
                .min_h(z(208.))
                .rounded(z(12.))
                .border_1()
                .border_color(t.border)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .px(z(24.))
                .text_size(z(14.))
                .child("Could not load activity")
                .child(
                    div()
                        .mt(z(4.))
                        .text_size(z(11.))
                        .text_color(t.muted)
                        .child(self.activity.error.clone().unwrap_or_default()),
                )
                .child(
                    self.button("activity-retry", self.tr("Retry", "重试"))
                        .mt(z(16.))
                        .h(z(28.))
                        .border_1()
                        .border_color(t.border)
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.activity.refresh();
                            cx.notify()
                        })),
                )
        };
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .pt(px(l.shell.page_top))
            .child(
                div()
                    .id("activity-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .px(z(32.))
                    .pb(z(64.))
                    .pt(z(8.))
                    .child(
                        div().w(px(self.activity_page_width())).min_w_0()
                            .max_w(z(800.))
                            .mx_auto()
                            .flex()
                            .flex_col()
                            .gap(z(32.))
                            .text_color(t.fg)
                            .font_weight(FontWeight(l.type_scale.ui_weight)).text_size(z(12.)).line_height(relative(4./3.))
                            .child(header)
                            .child(panel.flex_shrink_0().w_full().min_w_0()),
                    ),
            )
    }
    fn activity_loading(&self) -> Div {
        let t = self.theme;
        let l = self.layout();
        let z = |n| px(l.px(n));
        let skeleton = |w, h| div().w(z(w)).h(z(h)).rounded(z(4.)).bg(t.bubble);
        let mut row = div()
            .flex()
            .border_b_1()
            .border_color(crate::theme::alpha(t.border, 0.45));
        for _ in 0..5 {
            row = row.child(
                div()
                    .flex_1()
                    .h(z(80.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(z(8.))
                    .child(skeleton(56., 20.))
                    .child(skeleton(80., 10.)),
            );
        }
        div()
            .rounded(z(12.))
            .border_1()
            .border_color(t.border)
            .overflow_hidden()
            .child(row)
            .child(
                div()
                    .p(z(24.))
                    .flex()
                    .flex_col()
                    .gap(z(20.))
                    .child(skeleton(160., 16.))
                    .child(div().h(z(160.)).w_full().rounded(z(4.)).bg(t.bubble)),
            )
    }
    fn activity_panel(&self, stats: &Value, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let l = self.layout();
        let z = |n| px(l.px(n));
        let zh = self.zh();
        let summary = &stats["summary"];
        let n = |key: &str| summary[key].as_i64().unwrap_or(0);
        let count = |key: &str| activity::compact(n(key) as f64, zh);
        let border = crate::theme::alpha(t.border, 0.45);
        let cards = [
            (count("total_tasks"), self.tr("Lifetime tasks", "累计任务")),
            (count("total_turns"), self.tr("Prompt turns", "对话轮次")),
            (count("total_tool_calls"), self.tr("Tool calls", "工具调用")),
            (
                activity::unit(
                    n("current_streak_days"),
                    self.tr("day", "天"),
                    self.tr("days", "天"),
                ),
                self.tr("Current streak", "当前连续活跃"),
            ),
            (
                activity::unit(
                    n("longest_streak_days"),
                    self.tr("day", "天"),
                    self.tr("days", "天"),
                ),
                self.tr("Longest streak", "最长连续活跃"),
            ),
        ];
        let mut totals = div().flex().min_w(z(660.));
        for (i, (value, label)) in cards.into_iter().enumerate() {
            totals = totals.child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(z(80.))
                    .px(z(16.))
                    .py(z(16.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .text_size(z(18.)).line_height(z(28.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(value),
                    )
                    .child(
                        div()
                            .mt(z(2.))
                            .text_size(z(11.))
                            .text_color(t.muted)
                            .child(label),
                    )
                    .when(i < 4, |d| {
                        d.child(
                            div()
                                .absolute()
                                .right_0()
                                .top(z(22.))
                                .w(z(1.))
                                .h(z(36.))
                                .bg(border),
                        )
                    }),
            );
        }
        let mut selector = div().flex().rounded(z(8.)).p(z(2.)).bg(t.panel);
        for (key, en, cn) in [
            ("tasks", "Tasks", "任务"),
            ("turns", "Turns", "轮次"),
            ("tool_calls", "Tools", "工具"),
        ] {
            let selected = self.activity.metric == key;
            selector = selector.child(
                div()
                    .id(key).focusable().tab_stop(true)
                    .child({let mut node=accesskit::Node::new(accesskit::Role::Button);node.set_label(self.tr(en,cn));node.set_toggled(if selected {accesskit::Toggled::True}else{accesskit::Toggled::False});crate::accessibility::control_marker(format!("activity-metric-{key}"),node)})
                    .cursor_pointer()
                    .rounded(z(6.))
                    .px(z(10.))
                    .py(z(4.))
                    .text_size(z(11.))
                    .text_color(if selected { t.fg } else { t.subtle })
                    .when(selected, |d| d.bg(t.bg).shadow_sm())
                    .hover(move |d| d.text_color(t.fg))
                    .child(self.tr(en, cn))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.activity.metric = key;
                        cx.notify()
                    })),
            );
        }
        let days = stats["daily"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let grid = activity::grid(days, self.activity.metric);
        let weeks = grid["weeks"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let labels = activity::month_labels(weeks, zh);
        let max = grid["max"].as_f64().unwrap_or(0.);
        // CSS scrollable overflow includes the final unwrapped month label.
        // GPUI measures direct child boxes, so expose that visual overflow as
        // scroll extent while leaving the actual 53-column grid unchanged.
        let grid_width=(self.activity_page_width()-l.px(50.)).max(l.px(680.));
        let week_count=weeks.len();
        let last_month=labels.last().cloned().unwrap_or_default();
        let mut month_font=font(".AppleSystemUIFont");month_font.weight=FontWeight(l.type_scale.ui_weight);
        let run=TextRun {len:last_month.len(),font:month_font,color:t.subtle,background_color:None,underline:None,strikethrough:None,letter_spacing:px(0.),font_size:None,inline_box:None};
        let label_overflow=self.activity.heatmap_label_overflow;
        let weak=cx.entity().downgrade();
        let mut columns = div().flex().gap(z(4.));
        let mut months = div()
            .mt(z(8.))
            .flex()
            .gap(z(4.))
            .text_size(z(10.))
            .text_color(t.subtle);
        for (week_index, week) in weeks.iter().enumerate() {
            let mut column = div().min_w_0().flex_1().flex().flex_col().gap(z(4.));
            for (day_index, cell) in week.as_array().into_iter().flatten().enumerate() {
                let mut item = div()
                    .id(SharedString::from(format!(
                        "activity-cell-{week_index}-{day_index}"
                    )))
                    .w_full()
                    .min_h(z(8.))
                    .rounded(z(3.));
                item.style().aspect_ratio = Some(1.);
                if !cell.is_null() {
                    let value = cell["value"].as_f64().unwrap_or(0.);
                    let level = activity::level(value, max);
                    let color = if level == 0 {
                        crate::theme::alpha(t.bubble, 0.65)
                    } else {
                        crate::theme::alpha(t.feedback.info, [0., 0.25, 0.45, 0.70, 1.][level])
                    };
                    let date = cell["date"].as_str().unwrap_or_default();
                    let label = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                        .map(|d| activity::date(d, zh))
                        .unwrap_or_else(|_| date.into());
                    let text = format!("{label}: {}", cell["value"]);
                    item = item.bg(color).tooltip(move |_, cx| {
                        cx.new(|_| ActivityTooltip {
                            text: text.clone(),
                            theme: t,
                        })
                        .into()
                    });
                }
                column = column.child(item);
            }
            columns = columns.child(column);
            months = months.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_nowrap()
                    .child(labels[week_index].clone()),
            );
        }
        let heatmap = div().w_full().min_w_0()
            .p(z(24.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(z(12.))
                    .child(
                        div()
                            .text_size(z(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.tr("Activity over the last year", "最近一年的活动")),
                    )
                    .child(selector),
            )
            .child(
                div()
                    .id("activity-heatmap-scroll").w_full().min_w_0()
                    .relative().focusable().tab_stop(true)
                    .mt(z(16.))
                    .overflow_x_scroll()
                    .track_scroll(&self.activity.heatmap_scroll)
                    .on_key_down(cx.listener(|s,event:&KeyDownEvent,_,cx| {
                        if event.keystroke.modifiers.platform || event.keystroke.modifiers.control || event.keystroke.modifiers.alt {return}
                        let dx=match event.keystroke.key.as_str(){"left"=>40.,"right"=>-40.,_=>return};
                        let mut offset=s.activity.heatmap_scroll.offset();offset.x+=px(dx);s.activity.heatmap_scroll.set_offset(offset);cx.stop_propagation();cx.notify();
                    }))
                    .pb(z(4.))
                    .child(div().w(px(grid_width+label_overflow)).child(div().w(px(grid_width)).child(columns.relative().child(crate::accessibility::semantic_marker("activity-heatmap-image",accesskit::Role::Image,self.tr("Activity over the last year","最近一年的活动")))).child(months)))
                    .child(canvas(move|_,w,cx| {
                        let cell_width=(grid_width-l.px(4.)*week_count.saturating_sub(1) as f32)/week_count.max(1) as f32;
                        let last_width=f32::from(w.text_system().shape_line(last_month.into(),px(l.px(10.)),&[run],None).width);
                        let overflow=(last_width-cell_width).max(0.);
                        if (overflow-label_overflow).abs()>0.1 {w.defer(cx,move|_,cx| {let _=weak.update(cx,|s,cx| {s.activity.heatmap_label_overflow=overflow;cx.notify();});});}
                    },|_,_,_,_|{}).absolute().inset_0())
                    .child(crate::accessibility::horizontal_scroll_marker("activity-heatmap-scroll",self.activity.heatmap_scroll.clone())),
            );
        let mut insights = div().flex().flex_col().gap(z(12.)).mt(z(16.));
        for (label, value) in [
            (self.tr("Active days", "活跃天数"), count("active_days")),
            (
                self.tr("Harness runs", "智能体运行次数"),
                count("total_runs"),
            ),
            (
                self.tr("Harnesses used", "使用过的智能体"),
                count("total_harnesses"),
            ),
            (
                self.tr("Turns per task", "每任务平均轮次"),
                activity::number(if n("total_tasks") == 0 {
                    0.
                } else {
                    n("total_turns") as f64 / n("total_tasks") as f64
                }),
            ),
        ] {
            insights = insights.child(
                div()
                    .flex()
                    .justify_between()
                    .items_baseline()
                    .gap(z(16.))
                    .child(div().text_size(z(11.)).text_color(t.muted).child(label))
                    .child(
                        div()
                            .text_size(z(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(value),
                    ),
            );
        }
        let wide = self.viewport_width >= l.px(1024.);
        let insight_panel = div()
            .p(z(24.))
            .when(wide, |d| {
                d.w(relative(0.36)).border_r_1().border_color(border)
            })
            .child(
                div()
                    .text_size(z(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.tr("Activity insights", "活动概览")),
            )
            .child(insights);
        let mut breakdown = div()
            .p(z(24.))
            .min_w_0()
            .when(wide, |d| d.flex_1())
            .when(!wide, |d| d.border_t_1().border_color(border))
            .child(
                div()
                    .text_size(z(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.tr("Harness breakdown", "智能体维度")),
            );
        let harnesses = stats["harnesses"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if harnesses.is_empty() {
            breakdown = breakdown.child(
                div()
                    .mt(z(16.))
                    .min_h(z(96.))
                    .flex()
                    .items_center()
                    .gap(z(12.))
                    .text_size(z(11.))
                    .text_color(t.muted)
                    .child(icon("bot.svg", l.px(16.)))
                    .child(self.tr(
                        "Start a task to see harness-level activity here.",
                        "开始一个任务后，这里会显示智能体维度的统计。",
                    )),
            );
        }
        for (index, h) in harnesses.iter().enumerate() {
            let id = h["harness_id"].as_str().unwrap_or_default();
            let agent = self.agents.iter().find(|a| a.id == id);
            let label = agent
                .map(|a| a.label.clone())
                .unwrap_or_else(|| activity::harness_name(id));
            let date = h["last_active_at"]
                .as_i64()
                .and_then(chrono::DateTime::from_timestamp_millis)
                .map(|d| activity::date(d.with_timezone(&chrono::Local).date_naive(), zh))
                .unwrap_or_default();
            let mut counts = div()
                .flex()
                .gap(z(12.))
                .text_size(z(10.))
                .text_color(t.muted);
            for (key, singular, plural) in [
                ("tasks", self.tr("task", "任务"), self.tr("tasks", "任务")),
                ("runs", self.tr("run", "次运行"), self.tr("runs", "次运行")),
                (
                    "tool_calls",
                    self.tr("tool", "次工具"),
                    self.tr("tools", "次工具"),
                ),
            ] {
                counts = counts.child(activity::unit(
                    h[key].as_i64().unwrap_or(0),
                    singular,
                    plural,
                ));
            }
            let percent = if n("total_turns") == 0 {
                0.
            } else {
                h["turns"].as_f64().unwrap_or(0.) / n("total_turns") as f64 * 100.
            };
            let icon_box = div()
                .size(z(28.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(z(6.))
                .bg(t
                    .color("info-subtle")
                    .unwrap_or(crate::theme::alpha(t.feedback.info, 0.12)))
                .text_color(t.feedback.info);
            let icon_box = if let Some(url) = agent.and_then(|a| a.icon.clone()) {
                icon_box.child(img(SharedString::from(url)).size(z(14.)))
            } else {
                icon_box.child(icon("bot.svg", l.px(14.)))
            };
            breakdown = breakdown.child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(z(12.))
                    .py(z(12.))
                    .when(index == 0, |d| d.mt(z(12.)).pt(z(4.)))
                    .when(index > 0, |d| {
                        d.border_t_1()
                            .border_color(crate::theme::alpha(t.border, 0.35))
                    })
                    .when(index + 1 == harnesses.len(), |d| d.pb_0())
                    .child(icon_box)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(z(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate()
                                    .child(label),
                            )
                            .child(
                                div()
                                    .mt(z(2.))
                                    .text_size(z(10.))
                                    .text_color(t.subtle)
                                    .child(if zh {
                                        format!("最近活跃：{date}")
                                    } else {
                                        format!("Last active {date}")
                                    }),
                            ),
                    )
                    .when(self.viewport_width >= l.px(640.), |d| d.child(counts))
                    .child(
                        div()
                            .w(z(56.))
                            .flex_shrink_0()
                            .text_right()
                            .child(
                                div()
                                    .text_size(z(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(format!("{:.0}%", percent.round())),
                            )
                            .child(
                                div()
                                    .text_size(z(9.))
                                    .text_color(t.subtle)
                                    .child(self.tr("of turns", "轮次占比")),
                            ),
                    ),
            );
        }
        div()
            .rounded(z(12.))
            .border_1()
            .border_color(t.border)
            .overflow_hidden()
            .child(
                div()
                    .id("activity-summary-scroll")
                    .overflow_x_scroll()
                    .border_b_1()
                    .border_color(border)
                    .child(totals),
            )
            .child(heatmap)
            .child(
                div()
                    .flex()
                    .when(!wide, |d| d.flex_col())
                    .border_t_1()
                    .border_color(border)
                    .child(insight_panel)
                    .child(breakdown),
            )
    }
}
