use super::*;
impl Backchat {
    pub(in crate::app) fn focus_browser_dialog(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.browser_panel.dialog_focus_pending.take() {
            if let Some(tab) = self.browser_tab().filter(|t| t.id == id) {
                if self
                    .browser_panel
                    .plugin_dialogs
                    .get(&id)
                    .is_some_and(|d| d["type"] == "prompt")
                {
                    w.focus(&tab.dialog_input.read(cx).focus);
                } else {
                    w.focus(&self.focus);
                }
            }
        }
        if let Some(id) = self.browser_panel.page_focus_pending.take() {
            if let Some(tab) = self.browser_tab().filter(|t| t.id == id) {
                w.focus(&tab.view.read(cx).focus);
            }
        }
    }
    fn respond_browser_dialog(&mut self, accept: bool, cx: &mut Context<Self>) {
        if let Some(tab) = self.browser_tab() {
            let id = tab.id.clone();
            let text = tab.dialog_input.read(cx).text();
            tab.view.update(cx, |v, cx| {
                v.command(
                    json!({"op":"dialogResponse","accept":accept,"text":text}),
                    cx,
                )
            });
            self.browser_panel.plugin_dialogs.remove(&id);
            self.browser_panel.page_focus_pending = Some(id);
        }
        cx.notify();
    }

    pub(in crate::app) fn browser_escape(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .browser_tab()
            .is_some_and(|t| self.browser_panel.plugin_dialogs.contains_key(&t.id))
        {
            self.respond_browser_dialog(false, cx);
            return true;
        }
        if self.browser_tab().is_some_and(|t| t.find_open) {
            self.browser_action("closeFind", w, cx);
            return true;
        }
        if self.browser_panel.menu {
            self.browser_panel.menu = false;
            cx.notify();
            return true;
        }
        if self.browser_panel.annotation.picker.is_some() {
            self.cancel_browser_annotation(cx);
            return true;
        }
        false
    }
    pub(in crate::app) fn browser_shortcut(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.browser_panel.visible || self.page != Page::Chat {
            return false;
        }
        let key = &e.keystroke;
        if self
            .browser_tab()
            .is_some_and(|t| self.browser_panel.plugin_dialogs.contains_key(&t.id))
        {
            if key.key == "enter" || key.key == "escape" {
                self.respond_browser_dialog(key.key == "enter", cx);
                cx.stop_propagation();
                return true;
            }
            return false;
        }

        if (key.modifiers.platform || key.modifiers.control) && key.key.eq_ignore_ascii_case("f") {
            self.browser_action("find", w, cx);
            cx.stop_propagation();
            return true;
        }
        if key.key == "escape" && self.browser_tab().is_some_and(|t| t.find_open) {
            self.browser_action("closeFind", w, cx);
            cx.stop_propagation();
            return true;
        }
        false
    }
    fn menu_item(
        &self,
        action: &'static str,
        label: &'static str,
        asset: &'static str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let l = self.layout();
        self.button(format!("browser-menu-{action}"), "")
            .w_full()
            .h(px(l.px(32.)))
            .px(px(l.px(6.)))
            .gap(px(l.px(8.)))
            .text_size(px(l.px(12.)))
            .justify_start()
            .child(icon(asset, l.px(14.)))
            .child(label)
            .when(action == "find", |d| {
                d.child(div().flex_1()).child(
                    div()
                        .text_size(px(l.px(10.)))
                        .text_color(self.theme.subtle)
                        .child("⌘F"),
                )
            })
            .on_click(cx.listener(move |s, _, w, cx| s.browser_action(action, w, cx)))
    }
    pub(super) fn render_browser_menu(&self, cx: &Context<Self>, unified: bool) -> Stateful<Div> {
        let l = self.layout();
        let t = self.theme;
        let tab = self.browser_tab();
        let zoom = tab.map(|v| v.zoom).unwrap_or(1.);
        let separator = || div().h(px(1.)).my(px(l.px(4.))).bg(t.border);
        let mut menu = div()
            .id("browser-dropdown")
            .absolute()
            .top(px(l.px(if unified { 42. } else { 82. })))
            .right(px(l.px(12.)))
            .w(px(l.px(256.)))
            .p(px(l.px(6.)))
            .rounded(px(l.control.radius))
            .bg(t.panel)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                s.browser_panel.menu = false;
                cx.notify()
            }));
        menu = menu
            .child(self.menu_item("find", "Find in page", "search.svg", cx))
            .child(self.menu_item("print", "Print", "printer.svg", cx));
        let mut row = div()
            .flex()
            .h(px(l.px(36.)))
            .items_center()
            .gap(px(l.px(8.)))
            .px(px(l.px(6.)))
            .text_size(px(l.px(12.)))
            .child(div().flex_1().child("Zoom"));
        for (action, label) in [
            ("zoomOut", "−".to_owned()),
            ("zoomReset", format!("{}%", (zoom * 100.).round())),
            ("zoomIn", "+".to_owned()),
        ] {
            row = row.child(
                self.button(format!("browser-menu-{action}"), label)
                    .h(px(l.px(24.)))
                    .min_w(px(l.px(if action == "zoomReset" { 40. } else { 24. })))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.browser_action(action, w, cx);
                        s.browser_panel.menu = true;
                        cx.notify()
                    })),
            );
        }
        menu = menu
            .child(row)
            .child(separator())
            .child(self.menu_item("deviceToolbar", "Show device toolbar", "smartphone.svg", cx))
            .child(self.menu_item("screenshot", "Capture screenshot", "camera.svg", cx))
            .child(separator());
        for (action, label, asset) in [
            ("reload", "Reload page", "refresh.svg"),
            ("copy", "Copy address", "copy.svg"),
            ("external", "Open in default browser", "external-link.svg"),
        ] {
            menu = menu.child(self.menu_item(action, label, asset, cx).when(
                action == "external"
                    && tab.is_none_or(|t| {
                        let url = t.view.read(cx).url().to_ascii_lowercase();
                        !url.starts_with("http://") && !url.starts_with("https://")
                    }),
                |d| d.opacity(0.4),
            ));
        }
        menu = menu.child(separator());
        for (action, label, asset) in [
            ("import", "Import cookies and passwords…", "upload.svg"),
            ("credentials", "Passwords and autofill", "key-round.svg"),
            ("downloads", "Downloads", "download.svg"),
            ("clearData", "Clear browsing data", "trash.svg"),
        ] {
            menu = menu.child(self.menu_item(action, label, asset, cx));
        }
        menu.child(separator()).child(self.menu_item(
            "settings",
            "Browser settings",
            "settings.svg",
            cx,
        ))
    }
    pub(super) fn render_browser_dialog(&self, cx: &Context<Self>) -> Option<Div> {
        let tab = self.browser_tab()?;
        let dialog = self.browser_panel.plugin_dialogs.get(&tab.id)?;
        let l = self.layout();
        let t = self.theme;
        let prompt = dialog["type"] == "prompt";
        let mut body = div()
            .id("browser-js-dialog")
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .max_w(px(l.px(360.)))
            .w(relative(0.9))
            .p(px(l.px(20.)))
            .rounded(px(l.control.radius))
            .bg(t.panel)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .child(
                div()
                    .text_size(px(l.px(14.)))
                    .child(dialog["message"].as_str().unwrap_or("").to_owned()),
            );
        if prompt {
            body = body.child(
                div()
                    .mt(px(l.px(16.)))
                    .rounded(px(l.control.radius))
                    .border_1()
                    .border_color(t.border)
                    .px(px(l.px(8.)))
                    .child(tab.dialog_input.clone()),
            );
        }
        let mut buttons = div()
            .mt(px(l.px(16.)))
            .flex()
            .justify_end()
            .gap(px(l.px(8.)));
        for (accept, label) in [(false, "Cancel"), (true, "OK")] {
            if !accept && dialog["type"] == "alert" {
                continue;
            }
            buttons = buttons.child(
                self.button(format!("browser-dialog-{accept}"), label)
                    .on_click(cx.listener(move |s, _, _, cx| s.respond_browser_dialog(accept, cx))),
            );
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(rgba(0x00000044))
                .flex()
                .items_center()
                .justify_center()
                .child(body.child(buttons)),
        )
    }
}

impl Backchat {
    pub(super) fn render_browser_new_tab(&self, cx: &Context<Self>) -> AnyElement {
        let l = self.layout();
        let t = self.theme;
        let artifacts = self
            .store
            .as_ref()
            .and_then(|s| s.workspace_artifacts(&self.active).ok())
            .unwrap_or_default();
        let mut seen = HashSet::new();
        let mut pages = vec![];
        for page in artifacts["services"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| json!({"url":v}))
            .chain(
                artifacts["sources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|v| v["kind"] == "web")
                    .map(|v| json!({"url":v["uri"],"title":v["label"]})),
            )
        {
            let url = page["url"].as_str().unwrap_or("");
            if url.to_ascii_lowercase().starts_with("http://")
                || url.to_ascii_lowercase().starts_with("https://")
            {
                if seen.insert(visit_key(url)) {
                    pages.push(page)
                }
            }
        }
        pages.sort_by_key(|p| {
            !url::Url::parse(p["url"].as_str().unwrap_or(""))
                .ok()
                .is_some_and(|u| {
                    matches!(
                        u.host_str().unwrap_or("").trim_matches(['[', ']']),
                        "localhost" | "127.0.0.1" | "0.0.0.0" | "::1"
                    )
                })
        });
        pages.truncate(8);
        let keys = pages
            .iter()
            .map(|p| visit_key(p["url"].as_str().unwrap_or("")))
            .collect::<HashSet<_>>();
        let recent = self
            .browser_panel
            .history
            .iter()
            .filter(|p| !keys.contains(&visit_key(p["url"].as_str().unwrap_or(""))))
            .take(8)
            .cloned()
            .collect::<Vec<_>>();
        if pages.is_empty() && recent.is_empty() {
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(l.px(8.)))
                .px(px(l.px(24.)))
                .child(icon("globe.svg", l.px(20.)).text_color(t.subtle))
                .child(
                    div()
                        .text_size(px(l.px(12.)))
                        .text_color(t.muted)
                        .child(self.tr("Type an address or search above", "在上方输入网址或搜索")),
                )
                .into_any_element();
        }
        let mut body = div()
            .id("browser-new-tab-page")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pt(px(l.px(12.)))
            .pb(px(l.px(32.)));
        for (label, rows, removable) in [
            (self.tr("This task", "此任务"), pages, false),
            (self.tr("Recent", "最近访问"), recent, true),
        ] {
            if rows.is_empty() {
                continue;
            }
            let mut section = div()
                .pl(px(l.px(10.)))
                .pr(px(l.px(8.)))
                .mb(px(l.px(16.)))
                .child(
                    div()
                        .ml(px(l.px(8.)))
                        .text_size(px(l.px(12.)))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.muted)
                        .child(label),
                );
            for (index, row) in rows.into_iter().enumerate() {
                let url = row["url"].as_str().unwrap_or("").to_owned();
                let target = url.clone();
                let remove = url.clone();
                let host = backchat_core::browser::address_label(&url);
                let label = row["title"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&host)
                    .trim()
                    .to_owned();
                let mut line = div().relative().mt(px(l.px(2.))).child(
                    self.button(format!("browser-page-{removable}-{index}"), "")
                        .w_full()
                        .h(px(l.px(32.)))
                        .px_0()
                        .pr(px(l.px(32.)))
                        .justify_start()
                        .gap(px(l.px(12.)))
                        .child(
                            div()
                                .size(px(l.px(32.)))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(self.browser_favicon(row["faviconUrl"].as_str(),l.px(16.),false)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_baseline()
                                .gap(px(l.px(8.)))
                                .child(
                                    div()
                                        .max_w(relative(0.7))
                                        .truncate()
                                        .text_size(px(l.px(14.)))
                                        .child(label.clone()),
                                )
                                .when(label != host, |d| {
                                    d.child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(l.px(11.)))
                                            .text_color(t.subtle)
                                            .child(host),
                                    )
                                }),
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if let Some(tab) = s.browser_tab() {
                                tab.view.update(cx, |v, cx| v.navigate(&target, cx));
                            }
                        })),
                );
                if removable {
                    line = line.child(
                        self.button(format!("browser-remove-visit-{index}"), "")
                            .absolute()
                            .right(px(l.px(4.)))
                            .top(px(l.px(4.)))
                            .size(px(l.px(24.)))
                            .child(icon("x.svg", l.px(14.)))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.browser_panel.history.retain(|p| {
                                    visit_key(p["url"].as_str().unwrap_or("")) != visit_key(&remove)
                                });
                                s.save_browser_history();
                                cx.notify()
                            })),
                    );
                }
                section = section.child(line);
            }
            body = body.child(section);
        }
        body.into_any_element()
    }
}
