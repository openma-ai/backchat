//! Source shell/RenameDialog.tsx + ui/dialog.tsx.
use super::*;
pub(super) struct RenameState {
    container: FocusHandle,
    pub return_focus: Option<FocusHandle>,
}
impl RenameState {
    pub fn new(cx: &App) -> Self {
        Self {
            container: cx.focus_handle(),
            return_focus: None,
        }
    }
}
impl Backchat {
    pub(super) fn close_rename(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        if let Some(f) = self.rename_dialog.return_focus.take() {
            w.focus(&f);
        }
        cx.notify();
    }
    pub(super) fn render_rename_dialog(&self, cx: &Context<Self>) -> AnyElement {
        let t = self.theme;
        let l = self.layout();
        let z = l.scale;
        let d = l.dialog;
        let disabled = self.form.read(cx).text().trim().is_empty();
        let button = |id: &str, label: &str, disabled: bool| {
            let primary = id == "rename-save";
            div()
                .id(SharedString::from(id.to_owned()))
                .when(!disabled, |d| d.focusable().tab_stop(true))
                .relative()
                .child(crate::accessibility::marker_outset(
                    id.to_owned(),
                    accesskit::Role::Button,
                    if id == "rename-close" {
                        "Close".to_string()
                    } else {
                        label.to_owned()
                    },
                    None,
                    disabled,
                    z.floor().max(1.),
                ))
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .h(px(d.button_height))
                .px(px(d.button_padding))
                .border(px(z.floor().max(1.)))
                .border_color(rgba(0))
                .rounded(px(l.control.radius))
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(l.type_scale.body))
                .line_height(px(l.type_scale.ui_leading))
                .when(!disabled, |d| {
                    d.focus_visible(move |style| style.border_color(t.control.focus_ring))
                })
                .child(crate::backdrop::button_focus_ring_scaled(
                    t.control.focus_ring,
                    l.control.radius,
                    disabled,
                    z,
                ))
                .child(crate::backdrop::button_surface(
                    t,
                    l.control.radius,
                    z.floor().max(1.),
                    primary,
                    disabled,
                ))
                .text_color(if disabled {
                    t.text.disabled
                } else if primary {
                    t.bg
                } else {
                    t.fg
                })
                .when(!disabled, |d| {
                    d.hover(move |d| d.text_color(if primary { t.bg } else { t.fg }))
                })
                .child(label.to_owned())
        };
        let panel = div()
            .id("rename-dialog")
            .relative()
            .w(px(d.width))
            .max_w(px((self.viewport_width - 32. * z).max(0.)))
            .p(px(d.padding))
            .rounded(px(d.radius))
            .bg(t.bg)
            .font_weight(FontWeight(430.))
            .text_size(px(l.type_scale.body))
            .line_height(px(l.type_scale.ui_leading))
            .flex()
            .flex_col()
            .gap(px(d.gap))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(crate::backdrop::dialog_surface_ring_scaled(
                t.fg, d.radius, z,
            ))
            .child(
                div()
                    .h(px(16. * z))
                    .line_height(px(16. * z))
                    .text_size(px(16. * z))
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.tr("Rename", "重命名")),
            )
            .child(
                div()
                    .relative()
                    .h(px(d.input_height))
                    .w_full()
                    .rounded(px(l.control.radius))
                    .bg(t.surface.panel.opacity(0.6))
                    .child(self.form.clone())
                    .child(crate::backdrop::input_focus_ring(
                        self.form.read(cx).focus.clone(),
                        t.control.focus_ring,
                        l.control.radius,
                        2. * z,
                    )),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(l.control.radius))
                    .child(
                        button("rename-cancel", self.tr("Cancel", "取消"), false)
                            .on_click(cx.listener(|s, _, w, cx| s.close_rename(w, cx))),
                    )
                    .child(
                        button("rename-save", self.tr("Save", "保存"), disabled)
                            .when(!disabled, |d| {
                                d.on_click(cx.listener(|s, _, w, cx| s.submit_form(w, cx)))
                            }),
                    ),
            )
            .child(
                button("rename-close", "", false)
                    .absolute()
                    .top(px(l.control.radius))
                    .right(px(l.control.radius))
                    .size(px(l.control.height))
                    .p_0()
                    .border(px(z.floor().max(1.)))
                    .border_color(rgba(0))
                    .rounded(px(l.control.radius))
                    .child(icon("x.svg", 16. * z))
                    .on_click(cx.listener(|s, _, w, cx| s.close_rename(w, cx))),
            );
        div()
            .id("rename-overlay")
            .track_focus(&self.rename_dialog.container)
            .absolute()
            .inset_0()
            .child(crate::backdrop::dialog_backdrop_scaled(z))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| s.close_rename(w, cx)),
            )
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "tab"
                    && !e.keystroke.modifiers.platform
                    && !e.keystroke.modifiers.control
                    && !e.keystroke.modifiers.alt
                {
                    for _ in 0..128 {
                        if e.keystroke.modifiers.shift {
                            w.focus_prev();
                        } else {
                            w.focus_next();
                        }
                        if s.rename_dialog.container.contains_focused(w, cx) {
                            break;
                        }
                    }
                    w.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(crate::accessibility::modal(
                "rename-dialog",
                self.tr("Rename", "重命名"),
                self.tr(
                    "Choose a new name for this chat.",
                    "为这个对话设置一个新名称。",
                ),
                panel.into_any_element(),
            ))
            .into_any_element()
    }
}
