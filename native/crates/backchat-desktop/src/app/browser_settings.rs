//! Settings Browser follows the original PageScaffold, backend panels and controls.
use super::*;
impl Backchat {
    fn browser_settings_value(&self, key: &str) -> Value {
        self.config["browser"]
            .get(key)
            .cloned()
            .unwrap_or_else(|| backchat_core::settings::browser_defaults()[key].clone())
    }
    fn change_browser_setting(&mut self, key: &str, value: Value, cx: &mut Context<Self>) {
        let mut settings = backchat_core::settings::browser_defaults();
        if let Some(values) = self.config["browser"].as_object() {
            settings.as_object_mut().unwrap().extend(values.clone());
        }
        settings[key] = value;
        self.browser_panel.settings_choice = None;
        self.patch(json!({"browser":settings}), cx);
    }
    fn clear_browser_profile(&mut self, cx: &mut Context<Self>) {
        if self.browser_panel.clearing {
            return;
        }
        if self.browser_panel.service.is_none() {
            match backchat_core::browser::BrowserService::spawn(&self.root.join("browser-native")) {
                Ok(s) => self.browser_panel.service = Some(s),
                Err(e) => {
                    self.notice = Some(format!("Could not clear browser data: {e:#}"));
                    cx.notify();
                    return;
                }
            }
        }
        let service = self.browser_panel.service.clone().unwrap();
        self.browser_panel.clearing = true;
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.clear_profile_data(true, true) })
                .await;
            weak.update(cx, |s, cx| {
                s.browser_panel.clearing = false;
                s.notice = Some(match result {
                    Ok(()) => "Browser site data cleared".into(),
                    Err(e) => format!("Could not clear browser data: {e:#}"),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
    fn browser_setting_row(
        &self,
        title: &str,
        description: &str,
        control: impl IntoElement,
    ) -> Div {
        let l = self.layout();
        div()
            .flex()
            .items_center()
            .gap(px(l.px(20.)))
            .min_h(px(l.px(58.)))
            .px(px(l.px(14.)))
            .py(px(l.px(10.)))
            .border_b_1()
            .border_color(self.theme.border)
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(title.to_owned()),
                    )
                    .child(
                        div()
                            .mt(px(l.px(2.)))
                            .text_size(px(l.px(11.)))
                            .text_color(self.theme.text.muted)
                            .child(description.to_owned()),
                    ),
            )
            .child(control)
    }
    fn browser_setting_switch(&self, key: &'static str, cx: &Context<Self>) -> Stateful<Div> {
        let l = self.layout();
        let enabled = self.browser_settings_value(key) == true;
        div()
            .id(SharedString::from(format!("browser-setting-{key}")))
            .w(px(l.px(32.)))
            .h(px(l.px(18.)))
            .p(px(l.px(2.)))
            .rounded_full()
            .flex()
            .items_center()
            .when(enabled, |d| d.justify_end())
            .bg(if enabled {
                self.theme.brand
            } else {
                self.theme.control.hover
            })
            .cursor_pointer()
            .child(
                div()
                    .size(px(l.px(14.)))
                    .rounded_full()
                    .bg(self.theme.text.primary),
            )
            .on_click(
                cx.listener(move |s, _, _, cx| s.change_browser_setting(key, json!(!enabled), cx)),
            )
    }
    fn browser_setting_select(
        &self,
        key: &'static str,
        options: Vec<(Value, String)>,
        cx: &Context<Self>,
    ) -> Div {
        let l = self.layout();
        let current = self.browser_settings_value(key);
        let label = options
            .iter()
            .find(|(v, _)| *v == current)
            .map(|(_, l)| l.clone())
            .unwrap_or_default();
        let mut container = div().relative().w(px(l.px(174.))).child(
            self.button(format!("browser-select-{key}"), label)
                .w_full()
                .h(px(l.px(28.)))
                .border_1()
                .border_color(self.theme.border)
                .justify_between()
                .child(icon("chevron-down.svg", l.control.icon))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.browser_panel.settings_choice =
                        if s.browser_panel.settings_choice.as_deref() == Some(key) {
                            None
                        } else {
                            Some(key.into())
                        };
                    cx.notify()
                })),
        );
        if self.browser_panel.settings_choice.as_deref() == Some(key) {
            let mut menu = div()
                .absolute()
                .top(px(l.px(30.)))
                .right_0()
                .w_full()
                .p(px(l.px(4.)))
                .bg(self.theme.surface.raised)
                .rounded(px(l.control.radius))
                .border_1()
                .border_color(self.theme.border)
                .shadow_lg();
            for (index, (value, label)) in options.into_iter().enumerate() {
                menu = menu.child(
                    self.row(
                        format!("browser-option-{key}-{index}"),
                        label,
                        value == current,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.change_browser_setting(key, value.clone(), cx)
                    })),
                );
            }
            container = container.child(menu)
        }
        container
    }
    pub(super) fn render_browser_settings(&self, cx: &Context<Self>) -> Div {
        let l = self.layout();
        let t = self.theme;
        let mut page = div()
            .max_w(px(l.px(800.)))
            .w_full()
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(l.px(32.)))
            .text_size(px(l.type_scale.caption));
        page=page.child(div().flex().items_start().justify_between().gap(px(l.px(16.))).child(div().child(div().text_size(px(l.px(24.))).font_weight(FontWeight::MEDIUM).child(self.tr("Browser","浏览器"))).child(div().mt(px(l.px(8.))).text_color(t.text.muted).line_height(px(l.px(20.))).child("Manage the task-scoped browser and agent-facing browser backends."))).child(self.button("browser-settings-refresh","Refresh").text_size(px(l.type_scale.caption)).on_click(cx.listener(|_,_,_,cx|cx.notify()))));
        page = page.child(
            div()
                .flex()
                .items_center()
                .gap(px(l.px(12.)))
                .px(px(l.px(14.)))
                .py(px(l.px(12.)))
                .rounded(px(l.composer.radius))
                .border_1()
                .border_color(t.border)
                .bg(t.panel)
                .child(
                    div()
                        .size(px(l.px(36.)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("browser.svg", l.px(20.))),
                )
                .child(
                    div()
                        .flex_1()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child("Built-in browser"),
                        )
                        .child(
                            div()
                                .mt(px(l.px(2.)))
                                .text_size(px(l.px(11.)))
                                .text_color(t.text.muted)
                                .child("Show browser tabs and allow browser tools in tasks."),
                        ),
                )
                .child(self.browser_setting_switch("enabled", cx)),
        );
        let mut backends = div().child(self.section("BACKENDS"));
        backends = backends.child(self.browser_backend_panel(
            "In-app browser",
            "Available",
            "Backchat can open and inspect its embedded browser rail.",
            vec![("Backend".into(), "Chromium in-app browser".into())],
            false,
            cx,
        ));
        let registration = self
            .browser_panel
            .bridge
            .as_ref()
            .and_then(|b| b.registration());
        let health = self
            .browser_panel
            .bridge
            .as_ref()
            .map(|b| b.health())
            .unwrap_or(json!({}));
        let port = self
            .browser_panel
            .bridge
            .as_ref()
            .and_then(|b| url::Url::parse(b.url()).ok())
            .and_then(|u| u.port())
            .unwrap_or(29174);
        let failed = matches!(
            health["status"].as_str(),
            Some("command-error" | "command-timeout")
        );
        let status = if self.browser_panel.bridge_error.is_some() {
            "Unavailable"
        } else if registration.is_none() {
            "Waiting for extension"
        } else if failed {
            if health["status"] == "command-timeout" {
                "Command timeout"
            } else {
                "Command error"
            }
        } else {
            "Connected"
        };
        let summary = if registration.is_none() {
            "Load the unpacked extension and leave automation allowed in its popup."
        } else if failed {
            "The Chrome extension bridge is registered, but the last command failed."
        } else {
            "Chrome tabs are available to Backchat tools."
        };
        let mut rows = vec![("Bridge port".into(), port.to_string())];
        if let Some(reg) = &registration {
            for (label, key) in [
                ("Extension ID", "extensionId"),
                ("Version", "extensionVersion"),
                ("Profile", "profileName"),
                ("Instance", "instanceId"),
            ] {
                if let Some(value) = reg[key].as_str() {
                    rows.push((label.into(), value.into()));
                }
            }
            for (label, key) in [
                ("Bridge status", "status"),
                ("Last connected", "lastConnectedAt"),
                ("Last command", "lastCommandType"),
                ("Last error", "lastError"),
            ] {
                if let Some(value) = health[key].as_str() {
                    rows.push((label.into(), value.into()));
                }
            }
            for (label, key) in [
                ("Pending", "pendingCommandCount"),
                ("Queued", "queuedCommandCount"),
            ] {
                rows.push((label.into(), health[key].to_string()));
            }
        } else {
            rows.push(("Extension path".into(), "packages/browser-extension".into()));
        }
        if let Some(error) = &self.browser_panel.bridge_error {
            backends = backends.child(div().text_color(t.danger).child(error.clone()));
        }
        backends = backends.child(self.browser_backend_panel(
            "Chrome extension",
            status,
            summary,
            rows,
            registration.is_none(),
            cx,
        ));
        page = page.child(backends);
        let targets = || {
            vec![
                (json!("external"), "Default browser".into()),
                (json!("in_app"), "In-app browser".into()),
            ]
        };
        let mut general = div()
            .rounded(px(l.composer.radius))
            .border_1()
            .border_color(t.border)
            .bg(t.panel);
        general = general
            .child(self.browser_setting_row(
                "Web URLs and links",
                "Links opened from chat",
                self.browser_setting_select("web_link_target", targets(), cx),
            ))
            .child(self.browser_setting_row(
                "Local URLs",
                "Localhost, loopback, and file links",
                self.browser_setting_select("local_link_target", targets(), cx),
            ))
            .child(
                self.browser_setting_row(
                    "Default zoom",
                    "Applied when a browser tab opens",
                    self.browser_setting_select(
                        "default_zoom",
                        [0.8, 0.9, 1., 1.1, 1.25, 1.5]
                            .into_iter()
                            .map(|v| (json!(v), format!("{}%", (v * 100f64).round())))
                            .collect(),
                        cx,
                    ),
                ),
            )
            .child(self.browser_setting_row(
                "Annotation screenshots",
                "Screenshot evidence attached to page annotations",
                self.browser_setting_select(
                    "annotation_screenshots",
                    vec![
                        (json!("always"), "Always include".into()),
                        (json!("never"), "Never include".into()),
                    ],
                    cx,
                ),
            ))
            .child(
                self.browser_setting_row(
                    "Site data",
                    "Cookies, local storage, and cached files",
                    self.button(
                        "browser-clear-data",
                        if self.browser_panel.clearing {
                            "Clearing"
                        } else {
                            "Clear"
                        },
                    )
                    .border_1()
                    .border_color(t.border)
                    .on_click(cx.listener(|s, _, _, cx| s.clear_browser_profile(cx))),
                ),
            );
        page = page.child(div().child(self.section("GENERAL")).child(general));
        let location = self.browser_settings_value("download_path");
        let location = location
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("System Downloads folder");
        let downloads = div()
            .rounded(px(l.composer.radius))
            .border_1()
            .border_color(t.border)
            .bg(t.panel)
            .child(
                self.browser_setting_row(
                    "Location",
                    location,
                    self.button("browser-download-location", "Change")
                        .border_1()
                        .border_color(t.border)
                        .on_click(cx.listener(|_, _, _, cx| {
                            let task = cx.prompt_for_paths(PathPromptOptions {
                                files: false,
                                directories: true,
                                multiple: false,
                                prompt: Some("Choose download location".into()),
                            });
                            cx.spawn(async move |weak, cx| {
                                if let Ok(Ok(Some(paths))) = task.await {
                                    if let Some(path) = paths.first() {
                                        weak.update(cx, |s, cx| {
                                            s.change_browser_setting(
                                                "download_path",
                                                json!(path.to_string_lossy()),
                                                cx,
                                            )
                                        })
                                        .ok();
                                    }
                                }
                            })
                            .detach();
                        })),
                ),
            )
            .child(self.browser_setting_row(
                "Ask where to save each file",
                "Show a save dialog before downloads begin",
                self.browser_setting_switch("ask_before_download", cx),
            ));
        page = page.child(div().child(self.section("DOWNLOADS")).child(downloads));
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .pt(px(l.shell.page_top))
            .child(
                div()
                    .id("browser-settings-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .px(px(l.px(32.)))
                    .pt(px(l.px(8.)))
                    .pb(px(l.px(64.)))
                    .child(page),
            )
    }
    fn browser_backend_panel(
        &self,
        title: &str,
        status: &str,
        summary: &str,
        rows: Vec<(String, String)>,
        extension: bool,
        cx: &Context<Self>,
    ) -> Div {
        let l = self.layout();
        let t = self.theme;
        let mut panel = div()
            .mt(px(l.px(12.)))
            .p(px(l.px(16.)))
            .rounded(px(l.composer.radius))
            .border_1()
            .border_color(t.border)
            .bg(t.panel)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(l.px(8.)))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(l.type_scale.body))
                            .child(title.to_owned()),
                    )
                    .child(
                        div()
                            .px(px(l.px(6.)))
                            .py(px(l.px(2.)))
                            .rounded(px(l.control.radius))
                            .text_size(px(l.px(11.)))
                            .text_color(if status == "Connected" {
                                t.brand
                            } else {
                                t.text.muted
                            })
                            .child(status.to_owned()),
                    ),
            )
            .child(
                div()
                    .mt(px(l.px(4.)))
                    .text_color(t.text.muted)
                    .line_height(px(l.px(20.)))
                    .child(summary.to_owned()),
            );
        let mut grid = div().mt(px(l.px(16.))).flex().flex_wrap().gap(px(l.px(8.)));
        for (label, value) in rows {
            grid = grid.child(
                div()
                    .w(relative(0.48))
                    .min_w_0()
                    .px(px(l.px(12.)))
                    .py(px(l.px(8.)))
                    .bg(t.bg)
                    .rounded(px(l.control.radius))
                    .child(
                        div()
                            .text_size(px(l.px(11.)))
                            .text_color(t.text.subtle)
                            .child(label),
                    )
                    .child(
                        div()
                            .mt(px(l.px(2.)))
                            .font_family("Menlo")
                            .truncate()
                            .child(value),
                    ),
            );
        }
        panel = panel.child(grid);
        if extension {
            let mut permissions = div().flex().flex_wrap().gap(px(l.px(6.)));
            for permission in [
                "activeTab",
                "tabs",
                "scripting",
                "debugger",
                "webNavigation",
                "<all_urls>",
            ] {
                permissions = permissions.child(
                    div()
                        .px(px(l.px(6.)))
                        .py(px(l.px(2.)))
                        .rounded(px(l.control.radius))
                        .bg(t.bg)
                        .font_family("Menlo")
                        .text_size(px(l.px(11.)))
                        .child(permission),
                );
            }
            panel = panel
                .child(
                    div()
                        .mt(px(l.px(12.)))
                        .flex()
                        .gap(px(l.px(8.)))
                        .child(self.button("browser-extension-copy", "Copy path").on_click(
                            cx.listener(|_, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    "packages/browser-extension".into(),
                                ))
                            }),
                        ))
                        .child(
                            self.button("browser-extension-open", "Chrome extensions")
                                .on_click(
                                    cx.listener(|_, _, _, cx| cx.open_url("chrome://extensions")),
                                ),
                        ),
                )
                .child(
                    div()
                        .mt(px(l.px(12.)))
                        .border_t_1()
                        .border_color(t.border)
                        .pt(px(l.px(12.)))
                        .child(self.section("REQUIRED PERMISSIONS"))
                        .child(permissions),
                );
        }
        panel
    }
}
