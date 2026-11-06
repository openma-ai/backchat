//! Per-session scratch terminals, matching shell/BottomPanel.tsx lifetimes.
use super::*;
use crate::terminal::TerminalView;
struct Tab {
    id: String,
    label: String,
    view: Entity<TerminalView>,
}
#[derive(Default)]
struct Bucket {
    tabs: Vec<Tab>,
    active: usize,
    spawned: bool,
}
pub(super) struct TerminalPanel {
    pub open: bool,
    pub height: f32,
    pub drag: Option<(f32, f32)>,
    buckets: HashMap<String, Bucket>,
}
impl TerminalPanel {
    pub(super) fn stop_all(&self, cx: &mut Context<Backchat>) {
        for tab in self.buckets.values().flat_map(|b| &b.tabs) {
            let _ = tab.view.update(cx, |v, cx| v.cancel(cx));
        }
    }
    pub fn new(root: &std::path::Path) -> Self {
        let height = std::fs::read(root.join("backchat-native-ui.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v["bottom-panel-h"].as_f64())
            .unwrap_or(260.) as f32;
        Self {
            open: false,
            height: height.clamp(80., 600.),
            drag: None,
            buckets: HashMap::new(),
        }
    }
    pub fn persist(&self, root: &std::path::Path) {
        let _ = std::fs::write(
            root.join("backchat-native-ui.json"),
            json!({"bottom-panel-h":self.height}).to_string(),
        );
    }
    pub fn apply_theme(&self, t: Theme, cx: &mut Context<Backchat>) {
        for tab in self.buckets.values().flat_map(|b| &b.tabs) {
            tab.view.update(cx, |v, cx| v.set_theme(t, cx));
        }
    }
}
impl Backchat {
    fn terminal_key(&self) -> String {
        if self.active.starts_with("draft") {
            "__no_session__".into()
        } else {
            self.active.clone()
        }
    }
    pub(super) fn ensure_terminal(&mut self, cx: &mut Context<Self>) {
        if !self.terminal_panel.open {
            return;
        }
        let key = self.terminal_key();
        let bucket = self.terminal_panel.buckets.entry(key).or_default();
        if !bucket.spawned && bucket.tabs.is_empty() {
            self.spawn_terminal(cx);
        }
    }
    fn spawn_terminal(&mut self, cx: &mut Context<Self>) {
        let cwd = self.cwd.clone();
        let t = self.theme;
        let terminal = match backchat_core::terminal::Terminal::spawn(&cwd, 80, 24) {
            Ok(t) => t,
            Err(e) => {
                self.notice = Some(format!("Could not open terminal: {e:#}"));
                return;
            }
        };
        let view = cx.new(|cx| TerminalView::from_terminal(terminal, t, cx));
        let key = self.terminal_key();
        let bucket = self.terminal_panel.buckets.entry(key).or_default();
        bucket.tabs.push(Tab {
            id: Uuid::new_v4().to_string(),
            label: cwd.file_name().unwrap_or_default().to_string_lossy().into(),
            view,
        });
        bucket.active = bucket.tabs.len() - 1;
        bucket.spawned = true;
        cx.notify();
    }
    pub(super) fn toggle_terminal(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.terminal_panel.open = !self.terminal_panel.open;
        if self.terminal_panel.open {
            self.ensure_terminal(cx);
            if let Some(tab) = self
                .terminal_panel
                .buckets
                .get(&self.terminal_key())
                .and_then(|b| b.tabs.get(b.active))
            {
                w.focus(&tab.view.read(cx).focus);
            }
        } else {
            if let Some(b) = self.terminal_panel.buckets.get_mut(&self.terminal_key()) {
                if b.tabs.is_empty() {
                    b.spawned = false;
                }
            }
            w.focus(&self.input.read(cx).focus);
        }
        cx.notify();
    }
    pub(super) fn render_terminal(&self, cx: &Context<Self>) -> Div {
        let key = self.terminal_key();
        let mut bar = div().flex().items_center().gap_1().px_4().pt_3().pb_2();
        if let Some(bucket) = self.terminal_panel.buckets.get(&key) {
            for (index, tab) in bucket.tabs.iter().enumerate() {
                let close = tab.id.clone();
                bar = bar.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .h(px(26.))
                        .rounded_md()
                        .when(bucket.active == index, |d| d.bg(self.theme.panel))
                        .child(
                            self.button(format!("terminal-tab-{}", tab.id), "")
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(icon("terminal.svg", 14.).text_color(self.theme.muted))
                                .child(div().max_w(px(160.)).truncate().child(tab.label.clone()))
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    let key = s.terminal_key();
                                    if let Some(b) = s.terminal_panel.buckets.get_mut(&key) {
                                        b.active = index;
                                        if let Some(tab) = b.tabs.get(index) {
                                            w.focus(&tab.view.read(cx).focus);
                                        }
                                    }
                                    cx.notify()
                                })),
                        )
                        .child(
                            self.button(format!("terminal-close-{}", tab.id), "×")
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    let key = s.terminal_key();
                                    if let Some(b) = s.terminal_panel.buckets.get_mut(&key) {
                                        if let Some(tab) = b.tabs.iter().find(|t| t.id == close) {
                                            if tab.view.read(cx).is_alive() {
                                                let _ =
                                                    tab.view.update(cx, |view, cx| view.cancel(cx));
                                            } else {
                                                b.tabs.retain(|t| t.id != close);
                                                b.active =
                                                    b.active.min(b.tabs.len().saturating_sub(1));
                                            }
                                        }
                                    }
                                    cx.notify()
                                })),
                        ),
                );
            }
        }
        bar = bar
            .child(
                self.button("terminal-add", "")
                    .child(icon("plus.svg", 14.).text_color(self.theme.muted))
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.spawn_terminal(cx);
                        if let Some(tab) = s
                            .terminal_panel
                            .buckets
                            .get(&s.terminal_key())
                            .and_then(|b| b.tabs.get(b.active))
                        {
                            w.focus(&tab.view.read(cx).focus);
                        }
                    })),
            )
            .child(div().flex_1())
            .child(
                self.button("terminal-hide", "×")
                    .on_click(cx.listener(|s, _, w, cx| s.toggle_terminal(w, cx))),
            );
        let mut panel = div()
            .h(px(self.terminal_panel.height))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(self.theme.border)
            .child(
                div()
                    .id("terminal-resize")
                    .h(px(4.))
                    .cursor(CursorStyle::ResizeUpDown)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, e: &MouseDownEvent, _, cx| {
                            s.terminal_panel.drag =
                                Some((f32::from(e.position.y), s.terminal_panel.height));
                            cx.notify()
                        }),
                    ),
            )
            .child(bar);
        if let Some(tab) = self
            .terminal_panel
            .buckets
            .get(&key)
            .and_then(|b| b.tabs.get(b.active))
        {
            panel = panel.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px_4()
                    .pb_4()
                    .child(tab.view.clone()),
            );
        }
        panel
    }
}
