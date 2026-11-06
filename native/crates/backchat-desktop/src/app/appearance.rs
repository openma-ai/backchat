//! Settings Appearance mirrors the original mode cards, plugin selects and preview.
use super::*;
impl Backchat {
    pub(super) fn render_appearance(&self, cx: &Context<Self>) -> Div {
        let l = self.layout();
        let t = self.theme;
        let mut page=div().w_full().max_w(px(l.px(800.))).mx_auto().flex().flex_col().gap(px(l.px(32.))).text_size(px(l.type_scale.caption)).child(div().child(div().text_size(px(l.px(24.))).font_weight(FontWeight::MEDIUM).child(self.tr("Appearance","外观"))).child(div().mt_2().text_size(px(l.type_scale.caption)).line_height(px(l.type_scale.ui_leading)).text_color(t.text.muted).child(self.tr("Theme, language, font, and density. Applies immediately across all windows.","主题、语言、字体和密度。更改会立即应用到所有窗口。"))));
        let mut modes = div().flex().gap(px(l.px(12.)));
        for (mode, en, zh, icon_name) in [
            ("system", "Match system", "跟随系统", "monitor.svg"),
            ("light", "Light", "浅色", "sun.svg"),
            ("dark", "Dark", "深色", "moon.svg"),
        ] {
            let selected = self.config["appearance"]["theme"] == mode;
            let mut preview = div()
                .relative()
                .flex()
                .h(px(l.px(112.)))
                .overflow_hidden()
                .rounded(px(l.composer.radius))
                .border_1()
                .border_color(if selected {
                    t.control.focus_ring
                } else {
                    t.surface.panel_border
                })
                .child(mode_pane(mode != "light", l));
            if mode == "system" {
                preview = preview.child(mode_pane(false, l));
            }
            preview = preview.child(
                div()
                    .absolute()
                    .right(px(l.px(8.)))
                    .top(px(l.px(8.)))
                    .size(px(l.control.height))
                    .rounded(px(l.control.radius))
                    .bg(t.surface.canvas)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(icon_name, l.control.icon).text_color(t.text.primary)),
            );
            modes = modes.child(
                div()
                    .id(SharedString::from(format!("appearance-theme-{mode}")))
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .child(preview)
                    .child(
                        div()
                            .mt(px(l.px(8.)))
                            .text_center()
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if selected {
                                t.text.primary
                            } else {
                                t.text.muted
                            })
                            .child(self.tr(en, zh)),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.setting("appearance", "theme", json!(mode), cx)
                    })),
            );
        }
        page = page.child(self.appearance_section(self.tr("Mode", "明暗模式"), None, modes));
        let mut selects = div().flex().gap(px(l.px(12.)));
        for (dark, field, en, zh) in [
            (false, "light_theme_id", "Light theme", "浅色主题"),
            (true, "dark_theme_id", "Dark theme", "深色主题"),
        ] {
            let id = self.config["appearance"][field]
                .as_str()
                .unwrap_or(if dark {
                    "backchat-dark"
                } else {
                    "backchat-light"
                });
            let theme = Theme::named(id);
            selects = selects.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .p(px(l.px(12.)))
                    .rounded(px(l.composer.radius))
                    .border_1()
                    .border_color(t.surface.panel_border)
                    .bg(t.surface.panel)
                    .child(
                        div()
                            .mb(px(l.px(8.)))
                            .text_size(px(l.px(11.)))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text.muted)
                            .child(self.tr(en, zh)),
                    )
                    .child(
                        self.button(format!("appearance-select-{field}"), "")
                            .w_full()
                            .h(px(l.px(36.)))
                            .justify_start()
                            .gap(px(l.px(8.)))
                            .border_1()
                            .border_color(t.border)
                            .child(self.theme_glyph(theme))
                            .child(div().flex_1().truncate().child(
                                theme.definition()["name"].as_str().unwrap_or("").to_owned(),
                            ))
                            .child(
                                icon("chevron-down.svg", l.control.icon).text_color(t.text.subtle),
                            )
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.popup = Some(Popup::ThemeSelect(dark));
                                cx.notify()
                            })),
                    ),
            );
        }
        page=page.child(self.appearance_section(self.tr("Color theme","颜色主题"),Some(self.tr("Choose a concrete light and dark theme. Match system switches between them automatically.","分别选择浅色和深色主题；跟随系统时会在两者之间自动切换。")),div().child(selects).child(self.theme_preview(t))));
        let mut preferences = div().flex().flex_wrap().gap(px(l.px(20.)));
        for (label, field, choices) in [
            (
                self.tr("Language", "语言"),
                "language",
                vec![
                    ("system", self.tr("Match system", "跟随系统")),
                    ("en", "English"),
                    ("zh-CN", "简体中文"),
                ],
            ),
            (
                self.tr("Font size", "字体大小"),
                "font_size",
                vec![
                    ("sm", self.tr("Small", "小")),
                    ("md", self.tr("Medium", "中")),
                    ("lg", self.tr("Large", "大")),
                ],
            ),
            (
                self.tr("Density", "界面密度"),
                "density",
                vec![
                    ("compact", self.tr("Compact", "紧凑")),
                    ("default", self.tr("Default", "默认")),
                    ("roomy", self.tr("Roomy", "宽松")),
                ],
            ),
        ] {
            let mut options = div()
                .flex()
                .gap(px(l.px(4.)))
                .p(px(l.px(4.)))
                .rounded(px(l.composer.radius))
                .bg(t.surface.panel)
                .border_1()
                .border_color(t.surface.panel_border);
            for (value, label) in choices {
                let selected = self.config["appearance"][field] == value;
                options = options.child(
                    self.button(format!("appearance-{field}-{value}"), label.to_owned())
                        .flex_1()
                        .text_size(px(l.px(11.)))
                        .font_weight(if selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .when(selected, |d| {
                            d.bg(t.surface.canvas).text_color(t.text.primary)
                        })
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.setting("appearance", field, json!(value), cx)
                        })),
                );
            }
            preferences = preferences.child(
                self.appearance_section(label, None, options)
                    .flex_1()
                    .min_w(px(l.px(200.))),
            );
        }
        page = page.child(preferences);
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .pt(px(l.shell.page_top))
            .child(
                div()
                    .id("appearance-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .px(px(l.px(32.)))
                    .pt(px(l.px(8.)))
                    .pb(px(l.px(64.)))
                    .child(page),
            )
    }
    fn appearance_section(
        &self,
        label: &str,
        description: Option<&str>,
        body: impl IntoElement,
    ) -> Div {
        let l = self.layout();
        let t = self.theme;
        div()
            .child(
                div()
                    .mb(px(l.px(8.)))
                    .text_size(px(l.type_scale.caption))
                    .font_weight(FontWeight::MEDIUM)
                    .child(label.to_owned())
                    .when_some(description, |d, text| {
                        d.child(
                            div()
                                .mt(px(l.px(4.)))
                                .font_weight(FontWeight::NORMAL)
                                .text_size(px(l.px(11.)))
                                .line_height(px(l.px(16.)))
                                .text_color(t.text.muted)
                                .child(text.to_owned()),
                        )
                    }),
            )
            .child(body)
    }
    pub(super) fn theme_glyph(&self, t: Theme) -> Div {
        let l = self.layout();
        div()
            .size(px(l.px(24.)))
            .flex_shrink_0()
            .rounded(px(l.control.radius))
            .bg(t.surface.panel)
            .text_color(t.brand)
            .text_size(px(l.px(10.)))
            .font_weight(FontWeight::SEMIBOLD)
            .flex()
            .items_center()
            .justify_center()
            .child("Aa")
    }
    fn theme_preview(&self, theme: Theme) -> Div {
        let l = self.layout();
        let preview = &theme.definition()["preview"];
        let color =
            |key| crate::theme::parse_color(preview[key].as_str().unwrap_or("#000000")).unwrap();
        let (bg, surface, fg, accent) = (
            color("background"),
            color("surface"),
            color("foreground"),
            color("accent"),
        );
        let rail = div()
            .w(relative(0.22))
            .p(px(l.px(12.)))
            .bg(surface)
            .border_r_1()
            .border_color(rgba(0x0000000d))
            .child(
                div()
                    .w(px(l.px(48.)))
                    .h(px(l.px(8.)))
                    .rounded_full()
                    .bg(crate::theme::alpha(fg, 0.5)),
            )
            .child(
                div()
                    .mt(px(l.px(16.)))
                    .h(px(l.px(24.)))
                    .rounded(px(l.control.radius))
                    .bg(crate::theme::alpha(bg, 0.9)),
            )
            .child(
                div()
                    .mt(px(l.px(8.)))
                    .w(relative(2. / 3.))
                    .h(px(l.px(8.)))
                    .rounded_full()
                    .bg(crate::theme::alpha(fg, 0.25)),
            )
            .child(
                div()
                    .mt(px(l.px(8.)))
                    .w(relative(0.75))
                    .h(px(l.px(8.)))
                    .rounded_full()
                    .bg(crate::theme::alpha(fg, 0.25)),
            );
        let body = div()
            .flex_1()
            .min_w_0()
            .p(px(l.px(16.)))
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .text_size(px(l.type_scale.body))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .child(theme.definition()["name"].as_str().unwrap_or("").to_owned())
                    .child(
                        div()
                            .mt(px(l.px(4.)))
                            .max_w(px(l.px(420.)))
                            .text_size(px(l.px(10.)))
                            .text_color(crate::theme::alpha(fg, 0.65))
                            .child(
                                theme.definition()["description"]
                                    .as_str()
                                    .unwrap_or("")
                                    .to_owned(),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(l.px(8.)))
                    .mt(px(l.px(8.)))
                    .child(
                        div()
                            .flex_1()
                            .h(px(l.px(40.)))
                            .rounded(px(l.control.radius))
                            .border_1()
                            .border_color(rgba(0x0000001a))
                            .bg(rgba(0xffffff73)),
                    )
                    .child(
                        div()
                            .w(px(l.px(80.)))
                            .h(px(l.px(32.)))
                            .rounded(px(l.control.radius))
                            .bg(accent),
                    ),
            );
        let mut roles = div().flex().border_t_1().border_color(self.theme.border);
        for (label, color) in [
            ("Accent", theme.brand),
            ("Background", theme.bg),
            ("Foreground", theme.fg),
        ] {
            roles = roles.child(
                div()
                    .flex_1()
                    .px(px(l.px(12.)))
                    .py(px(l.px(8.)))
                    .flex()
                    .items_center()
                    .gap(px(l.px(8.)))
                    .text_size(px(l.px(10.)))
                    .text_color(self.theme.text.muted)
                    .child(
                        div()
                            .size(px(l.px(12.)))
                            .rounded_full()
                            .border_1()
                            .border_color(self.theme.border)
                            .bg(color),
                    )
                    .child(label),
            );
        }
        div()
            .mt(px(l.px(12.)))
            .rounded(px(l.composer.radius))
            .overflow_hidden()
            .border_1()
            .border_color(self.theme.surface.panel_border)
            .child(
                div()
                    .flex()
                    .min_h(px(l.px(128.)))
                    .bg(bg)
                    .child(rail)
                    .child(body),
            )
            .child(roles)
    }
}
fn mode_pane(dark: bool, l: LayoutTokens) -> Div {
    let (bg, sidebar, line) = if dark {
        (0x252423, 0x343332, 0x777674)
    } else {
        (0xf8f8f7, 0xe8e8e6, 0xb5b4b0)
    };
    div()
        .flex_1()
        .flex()
        .bg(rgb(bg))
        .child(div().w(relative(0.28)).bg(rgb(sidebar)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(l.px(8.)))
                .px(px(l.px(12.)))
                .child(
                    div()
                        .w(relative(0.75))
                        .h(px(l.px(6.)))
                        .rounded_full()
                        .bg(rgb(line)),
                )
                .child(
                    div()
                        .w(relative(0.5))
                        .h(px(l.px(6.)))
                        .rounded_full()
                        .bg(crate::theme::alpha(rgb(line).into(), 0.6)),
                )
                .child(
                    div()
                        .h(px(l.px(32.)))
                        .rounded(px(l.control.radius))
                        .border_1()
                        .border_color(rgba(0x0000000d))
                        .bg(rgba(0xffffff8c)),
                ),
        )
}
