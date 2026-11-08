//! Source shell/Topbar.tsx: its menu is distinct from sidebar context actions.
use super::*;
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};
#[derive(Clone, Copy, PartialEq)]
enum Action {
    Rename,
    Pin,
    End,
    Archive,
}
struct Entry {
    action: Action,
    label: String,
    icon: &'static str,
    danger: bool,
}
struct Tip {
    key: String,
    label: String,
    bounds: Bounds<Pixels>,
}
pub(super) struct TopbarState {
    trigger: FocusHandle,
    menu: FocusHandle,
    rows: RefCell<HashMap<String, FocusHandle>>,
    search: String,
    search_at: Instant,
    tip: Option<Tip>,
}
impl TopbarState {
    pub fn new(cx: &App) -> Self {
        Self {
            trigger: cx.focus_handle().tab_stop(true),
            menu: cx.focus_handle(),
            rows: Default::default(),
            search: String::new(),
            search_at: Instant::now(),
            tip: None,
        }
    }
}
impl Backchat {
    fn topbar_entries(&self, id: &str) -> Vec<Entry> {
        let pinned = self
            .sessions
            .iter()
            .find(|r| r.id == id)
            .is_some_and(|r| r.pinned_at.is_some());
        let mut entries = vec![
            Entry {
                action: Action::Rename,
                label: self.tr("Rename", "重命名").into(),
                icon: "",
                danger: false,
            },
            Entry {
                action: Action::Pin,
                label: if pinned {
                    self.tr("Unpin", "取消置顶")
                } else {
                    self.tr("Pin", "置顶")
                }
                .into(),
                icon: if pinned { "pin-off.svg" } else { "pin.svg" },
                danger: false,
            },
        ];
        if self.chats.get(id).is_some_and(|c| {
            !c.disposed
                && !c.initialized["agentCapabilities"]["sessionCapabilities"]["close"].is_null()
        }) {
            entries.push(Entry {
                action: Action::End,
                label: self.tr("End session runtime", "终止会话运行").into(),
                icon: "circle-stop.svg",
                danger: true,
            });
        }
        entries.push(Entry {
            action: Action::Archive,
            label: self.tr("Archive", "归档").into(),
            icon: "archive.svg",
            danger: false,
        });
        entries
    }
    fn topbar_row_focus(&self, index: usize, cx: &App) -> FocusHandle {
        self.topbar
            .rows
            .borrow_mut()
            .entry(format!("topbar-item-{index}"))
            .or_insert_with(|| cx.focus_handle())
            .clone()
    }
    fn open_topbar_menu(&mut self, keyboard: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.menu_anchor = self
            .accessibility
            .control_bounds("session-overflow")
            .map(|b| point(b.left(), b.bottom() + px(self.layout().menu.adjacent_gap)));
        self.popup = Some(Popup::Topbar(self.active.clone()));
        self.topbar.search.clear();
        if keyboard {
            w.focus(&self.topbar_row_focus(0, cx));
        } else {
            w.focus(&self.topbar.menu);
        }
        cx.notify();
    }
    pub(super) fn close_topbar_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if matches!(self.popup, Some(Popup::Topbar(_))) {
            self.popup = None;
            w.focus(&self.topbar.trigger);
            cx.notify();
            true
        } else {
            false
        }
    }
    pub(super) fn render_topbar_trigger(&self, cx: &Context<Self>) -> Stateful<Div> {
        let l = self.layout();
        self.named_button(
            "session-overflow",
            "",
            self.tr("Task actions", "会话操作"),
            false,
        )
        .track_focus(&self.topbar.trigger)
        .size(px(l.control.height))
        .p_0()
        .child(icon("more.svg", l.px(16.)).text_color(self.theme.subtle))
        .on_click(cx.listener(|s, _, w, cx| s.open_topbar_menu(false, w, cx)))
        .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
            if matches!(e.keystroke.key.as_str(), "down" | "enter" | "space") {
                w.prevent_default();
                cx.stop_propagation();
                s.open_topbar_menu(true, w, cx);
            }
        }))
    }
    fn choose_topbar(&mut self, id: &str, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        w.focus(&self.topbar.trigger);
        match action {
            Action::Rename => {
                let raw = self
                    .sessions
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| r.title.clone())
                    .unwrap_or_default();
                self.show_form(Popup::Rename(id.into()), raw, w, cx);
            }
            Action::Pin => {
                let pinned = self
                    .sessions
                    .iter()
                    .find(|r| r.id == id)
                    .is_some_and(|r| r.pinned_at.is_some());
                if let Some(store) = &self.store {
                    if let Err(e) = if pinned {
                        store.unpin_session(id)
                    } else {
                        store.pin_session(id, None)
                    } {
                        self.notice = Some(e.to_string());
                    }
                }
                self.refresh();
            }
            Action::End => {
                self.command(Command::EndSession {
                    local_id: id.into(),
                });
            }
            Action::Archive => self.request_archive_sessions(vec![id.into()], true, w, cx),
        }
        cx.notify();
    }
    fn topbar_key(&mut self, id: &str, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let entries = self.topbar_entries(id);
        let len = entries.len();
        let current = (0..len).find(|i| self.topbar_row_focus(*i, cx).is_focused(w));
        let key = e.keystroke.key.as_str();
        let next = match key {
            "down" => Some(current.map_or(0, |i| (i + 1).min(len - 1))),
            "up" => Some(current.map_or(len - 1, |i| i.saturating_sub(1))),
            "home" => Some(0),
            "end" => Some(len - 1),
            "enter" | "space" => {
                if let Some(i) = current {
                    self.choose_topbar(id, entries[i].action, w, cx);
                }
                None
            }
            "escape" => {
                self.close_topbar_menu(w, cx);
                None
            }
            "tab" => None,
            _ => {
                if e.keystroke.modifiers.platform
                    || e.keystroke.modifiers.control
                    || e.keystroke.modifiers.alt
                    || key.chars().count() != 1
                {
                    return;
                }
                if self.topbar.search_at.elapsed() > Duration::from_secs(1) {
                    self.topbar.search.clear();
                }
                self.topbar.search.push_str(&key.to_lowercase());
                self.topbar.search_at = Instant::now();
                let chars = self.topbar.search.chars().collect::<Vec<_>>();
                let search = if chars.iter().all(|c| Some(c) == chars.first()) {
                    chars.first().unwrap().to_string()
                } else {
                    self.topbar.search.clone()
                };
                (1..=len)
                    .map(|n| (current.map_or(len - 1, |i| i) + n) % len)
                    .find(|i| entries[*i].label.to_lowercase().starts_with(&search))
            }
        };
        if let Some(i) = next {
            w.focus(&self.topbar_row_focus(i, cx));
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
    pub(super) fn render_topbar_menu(&self, id: &str, cx: &Context<Self>) -> AnyElement {
        let l = self.layout();
        let m = l.menu;
        let t = self.theme;
        let id_owned = id.to_string();
        let key_id = id_owned.clone();
        let entries = self.topbar_entries(id);
        let mut body = div()
            .id("topbar-menu")
            .track_focus(&self.topbar.menu)
            .relative()
            .child(crate::accessibility::focus_marker_outset(
                "topbar-menu",
                accesskit::Role::Menu,
                self.tr("Task actions", "会话操作"),
                l.scale.floor().max(1.),
            ))
            .w(px(m.provider_context_min_width))
            .p(px(m.padding))
            .border(px(l.scale.floor().max(1.)))
            .border_color(t.border)
            .rounded(px(l.control.radius))
            .bg(t.bg)
            .shadow(vec![
                BoxShadow {
                    color: rgba(0x0000001a).into(),
                    offset: point(px(0.), px(l.px(4.))),
                    blur_radius: px(l.px(6.)),
                    spread_radius: px(-l.px(1.)),
                },
                BoxShadow {
                    color: rgba(0x0000001a).into(),
                    offset: point(px(0.), px(l.px(2.))),
                    blur_radius: px(l.px(4.)),
                    spread_radius: px(-l.px(2.)),
                },
            ])
            .child(crate::backdrop::dialog_surface_ring_border(
                t.fg,
                l.control.radius,
                l.scale,
                l.scale.floor().max(1.),
            ))
            .font_weight(FontWeight(l.type_scale.ui_weight))
            .text_size(px(l.type_scale.body))
            .line_height(px(l.type_scale.ui_leading))
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(
                cx.listener(move |s, e: &KeyDownEvent, w, cx| s.topbar_key(&key_id, e, w, cx)),
            )
            .on_key_up(|e: &KeyUpEvent, w, cx| {
                if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    w.prevent_default();
                    cx.stop_propagation();
                }
            })
            .on_action(cx.listener(|s, _: &crate::ClosePopup, w, cx| {
                s.close_topbar_menu(w, cx);
                cx.stop_propagation();
            }));
        for (index, entry) in entries.into_iter().enumerate() {
            if index == 2 {
                body = body.child(
                    div()
                        .h(px(l.px(1.)))
                        .my(px(m.separator_gap))
                        .mx(px(-m.padding))
                        .bg(t.border),
                );
            }
            let focus = self.topbar_row_focus(index, cx);
            let hover_focus = focus.clone();
            let leave_focus = self.topbar.menu.clone();
            let action = entry.action;
            let id = id_owned.clone();
            let label = entry.label.clone();
            body = body.child(
                div()
                    .id(SharedString::from(format!("topbar-item-{index}")))
                    .track_focus(&focus)
                    .relative()
                    .child(crate::accessibility::marker(
                        format!("topbar-item-{index}"),
                        accesskit::Role::MenuItem,
                        label,
                        None,
                        false,
                    ))
                    .min_h(px(l.control.height))
                    .px(px(m.item_padding_inline))
                    .py(px(m.item_padding_block))
                    .rounded(px(l.control.radius))
                    .flex()
                    .items_center()
                    .gap(px(m.item_gap))
                    .text_color(if entry.danger {
                        t.danger
                    } else {
                        t.control.foreground
                    })
                    .when(!entry.icon.is_empty(), |d| {
                        d.child(icon(entry.icon, l.control.icon).flex_shrink_0())
                    })
                    .child(div().flex_1().min_w_0().child(entry.label))
                    .focus(move |s| {
                        s.bg(t.control.hover).text_color(if entry.danger {
                            t.danger
                        } else {
                            t.control.active
                        })
                    })
                    .on_hover(cx.listener(move |_, hover, w, cx| {
                        w.focus(if *hover { &hover_focus } else { &leave_focus });
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |s, _, w, cx| s.choose_topbar(&id, action, w, cx))),
            );
        }
        let anchor = self.menu_anchor.unwrap_or(point(px(300.), px(45.)));
        let x = f32::from(anchor.x).round().clamp(
            m.viewport_margin,
            (self.viewport_width - m.provider_context_min_width - m.viewport_margin)
                .max(m.viewport_margin),
        );
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| {
                    s.close_topbar_menu(w, cx);
                }),
            )
            .child(
                crate::accessibility::isolate(
                    "topbar-menu",
                    body.max_h(px((self.viewport_height
                        - f32::from(anchor.y)
                        - m.viewport_margin)
                        .max(l.px(32.))))
                        .into_any_element(),
                )
                .absolute()
                .left(px(x))
                .top(anchor.y),
            )
            .into_any_element()
    }
    pub(super) fn render_external_badge(
        &self,
        key: &str,
        client: &str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let l = self.layout();
        let key = key.to_owned();
        let label = if self.zh() {
            format!("由 {client} 发起")
        } else {
            format!("Started by {client}")
        };
        div()
            .id(SharedString::from(key.clone()))
            .relative()
            .size(px(l.control.icon))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .text_color(self.theme.subtle)
            .child(crate::accessibility::semantic_marker(
                key.clone(),
                // Labeled HTML generic nodes are announced; AccessKit GenericContainer
                // is always filtered on macOS, so its native equivalent is Group.
                accesskit::Role::Group,
                label.clone(),
            ))
            .child(icon("external-source.svg", l.control.icon))
            .on_hover(cx.listener(move |s, hover, _, cx| {
                if *hover {
                    if let Some(bounds) = s.accessibility.control_bounds(&key) {
                        s.topbar.tip = Some(Tip {
                            key: key.clone(),
                            label: label.clone(),
                            bounds,
                        });
                    }
                } else if s.topbar.tip.as_ref().is_some_and(|t| t.key == key) {
                    s.topbar.tip = None;
                }
                cx.notify();
            }))
    }
    pub(super) fn render_external_tooltip(
        &self,
        w: &Window,
        _cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let tip = self.topbar.tip.as_ref()?;
        let l = self.layout();
        let t = self.theme;
        let text = tip.label.clone();
        let run = TextRun {
            len: text.len(),
            font: {
                let mut f = font(".AppleSystemUIFont");
                f.weight = FontWeight(l.type_scale.ui_weight);
                f
            },
            color: t.fg,
            background_color: None,
            underline: None,
            strikethrough: None,
            letter_spacing: px(0.),
            font_size: None,
            inline_box: None,
        };
        let width = (f32::from(
            w.text_system()
                .shape_line(text.clone().into(), px(l.px(11.)), &[run], None)
                .width,
        ) + l.px(14.))
        .min(l.px(320.))
        .min(self.viewport_width - l.px(16.));
        let above = f32::from(tip.bounds.top()) - l.menu.adjacent_gap >= l.px(32.);
        Some(
            div()
                .absolute()
                .left(tip.bounds.center().x - px(width / 2.))
                .w(px(width))
                .when(above, |d| {
                    d.bottom(px(self.viewport_height - f32::from(tip.bounds.top())))
                })
                .when(!above, |d| d.top(tip.bounds.bottom() + px(l.px(4.))))
                .px(px(l.px(6.)))
                .py(px(l.px(2.)))
                .rounded(px(l.px(6.)))
                .border(px(l.scale.floor().max(1.)))
                .border_color(t.border)
                .bg(t.panel)
                .shadow_md()
                .text_size(px(l.px(11.)))
                .line_height(px(l.px(16.)))
                .text_color(t.fg)
                .text_center()
                .child(crate::accessibility::semantic_marker_outset(
                    "external-source-tooltip",
                    accesskit::Role::Tooltip,
                    tip.label.clone(),
                    l.scale.floor().max(1.),
                ))
                .child(text)
                .into_any_element(),
        )
    }
}
