//! Original Settings/About.tsx layout, identity and update status messages.
use super::*;
pub(super) struct AboutState {
    pub service: backchat_core::app_update::AppUpdater,
    pub state: Value,
}
impl AboutState {
    pub fn new() -> Self {
        let service = backchat_core::app_update::AppUpdater::current();
        let state = service.snapshot();
        Self { service, state }
    }
}
impl Backchat {
    pub(crate) fn update_test_snapshot(&self) -> Value {
        self.about.state.clone()
    }
    pub(super) fn poll_about(&mut self, cx: &mut Context<Self>) {
        let state = self.about.service.snapshot();
        if state != self.about.state {
            self.about.state = state;
            cx.notify();
        }
        if !crate::quit_coordinator::pending(cx) && self.about.state["status"] == "ready" {
            if let Some(handle) = cx.active_window().or_else(|| cx.windows().first().copied()) {
                if self.about.service.claim_prompt(true) {
                    let service = self.about.service.clone();
                    let zh = self.zh();
                    cx.defer(move |cx| {
                        let fallback = service.clone();
                        if cx
                            .update_window(handle, move |_, window, cx| {
                                prompt_update(service, zh, window, cx)
                            })
                            .is_err()
                        {
                            fallback.finish_prompt();
                        }
                    });
                }
            }
        }
    }
    fn check_app_update(&mut self, cx: &mut Context<Self>) {
        let updater = self.about.service.clone();
        cx.spawn(async move |weak, cx| {
            let state = cx
                .background_executor()
                .spawn(async move { updater.check() })
                .await;
            weak.update(cx, |s, cx| {
                s.about.state = state;
                cx.notify()
            })
            .ok();
        })
        .detach();
    }
    fn about_row(&self, label: String, value: impl IntoElement, last: bool) -> Div {
        let l = self.layout();
        div()
            .min_h(px(l.px(40.)))
            .flex()
            .items_center()
            .gap(px(l.px(12.)))
            .px(px(l.px(12.)))
            .py(px(l.px(8.)))
            .when(!last, |d| {
                d.border_b_1()
                    .border_color(crate::theme::alpha(self.theme.border, 0.35))
            })
            .child(
                div()
                    .w(px(l.px(120.)))
                    .flex_shrink_0()
                    .text_color(self.theme.text.muted)
                    .child(label),
            )
            .child(div().flex_1().min_w_0().child(value))
    }
    pub(super) fn render_about(&self, cx: &Context<Self>) -> Div {
        let l = self.layout();
        let state = &self.about.state;
        let channel = match state["channel"].as_str() {
            Some("preview") => "update.channelPreview",
            Some("stable") => "update.channelStable",
            _ => "update.channelDev",
        };
        let mut identity = vec![self.translated(channel)];
        if state["build"].as_f64().unwrap_or(0.) > 0. {
            identity.push(
                self.translated("update.build")
                    .replace("{build}", &state["build"].to_string()),
            );
        }
        if let Some(commit) = state["commit"].as_str().filter(|s| !s.is_empty()) {
            identity.push(commit.chars().take(7).collect())
        }
        let busy = matches!(
            state["status"].as_str(),
            Some("checking" | "downloading" | "installing")
        );
        let version = state["version"].as_str().unwrap_or("…");
        let rows = div()
            .overflow_hidden()
            .rounded(px(l.composer.radius))
            .border_1()
            .border_color(self.theme.border)
            .bg(self.theme.panel)
            .child(
                self.about_row(
                    self.translated("about.version"),
                    div().child(format!("Backchat {version}")).child(
                        div()
                            .mt(px(l.px(2.)))
                            .font_family("Menlo")
                            .text_size(px(l.px(11.)))
                            .line_height(px(l.px(14.666667)))
                            .text_color(self.theme.text.muted)
                            .child(identity.join(" · ")),
                    ),
                    false,
                ),
            )
            .child(self.about_row(
                self.translated("about.engine"),
                div().child("Rust · GPUI 0.2.2 · Chromium 148"),
                false,
            ))
            .child(self.about_row(
                self.translated("about.protocol"),
                div().child("Agent Client Protocol 0.23"),
                false,
            ))
            .child(self.about_row(
                self.translated("about.config"),
                div().font_family("Menlo").child("~/.oma/config.toml"),
                true,
            ));
        let page = div()
            .max_w(px(l.px(800.)))
            .w_full()
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(l.px(32.)))
            .text_size(px(l.type_scale.caption))
            .line_height(px(l.px(16.)))
            .child(
                div()
                    .text_size(px(l.px(24.)))
                    .line_height(px(l.px(32.)))
                    .font_weight(FontWeight::MEDIUM)
                    .letter_spacing(px(l.px(-0.48)))
                    .child(self.translated("settings.about")),
            )
            .child(rows)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(l.px(8.)))
                    .child(
                        self.button(
                            "app-update-check",
                            self.translated(if state["status"] == "checking" {
                                "update.checking"
                            } else {
                                "update.check"
                            }),
                        )
                        .h(px(l.px(28.)))
                        .border_1()
                        .border_color(self.theme.border)
                        .when(busy, |d| d.opacity(0.5))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if !busy {
                                s.check_app_update(cx)
                            }
                        })),
                    )
                    .when(
                        state["status"] == "ready" && state["canInstall"] == true,
                        |d| {
                            d.child(
                                self.button(
                                    "app-update-install",
                                    self.translated("update.restart"),
                                )
                                .h(px(l.px(28.)))
                                .bg(self.theme.fg)
                                .text_color(self.theme.bg)
                                .on_click(cx.listener(
                                    |s, _, window, cx| {
                                        if !crate::quit_coordinator::pending(cx)
                                            && s.about.service.claim_prompt(false)
                                        {
                                            prompt_update(
                                                s.about.service.clone(),
                                                s.zh(),
                                                window,
                                                cx,
                                            );
                                        }
                                    },
                                )),
                            )
                        },
                    ),
            )
            .child(
                div()
                    .max_w(px(l.px(672.)))
                    .text_size(px(l.px(11.)))
                    .line_height(px(l.px(20.)))
                    .text_color(self.theme.text.muted)
                    .child(self.app_update_status()),
            )
            .child(
                div()
                    .max_w(px(l.px(672.)))
                    .text_size(px(l.px(11.)))
                    .line_height(px(l.px(20.)))
                    .text_color(self.theme.text.muted)
                    .child(self.translated("about.summary")),
            );
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .pt(px(l.shell.page_top))
            .child(
                div()
                    .id("about-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .px(px(l.px(32.)))
                    .pt(px(l.px(8.)))
                    .pb(px(l.px(64.)))
                    .child(page),
            )
    }
    fn app_update_status(&self) -> String {
        let s = &self.about.state;
        let block = s["installBlock"].as_str().unwrap_or("");
        if block == "dev" {
            return self.translated("update.devBlocked");
        }
        if block == "platform" {
            return self.translated("update.platformBlocked");
        }
        let key = match s["status"].as_str() {
            Some("checking") => "update.checking",
            Some("downloading") => "update.downloading",
            Some("upToDate") => "update.upToDate",
            Some("available") => "update.available",
            Some("ready") => "update.ready",
            Some("installing") => "update.restarting",
            Some("error") => match s["errorCode"].as_str() {
                Some("checksum") => "update.errorChecksum",
                Some("manifest") => "update.errorManifest",
                Some("install") => "update.errorInstall",
                _ => "update.errorNetwork",
            },
            _ => "update.idle",
        };
        let mut text = self.translated(key).replace(
            "{version}",
            s["available"]["version"]
                .as_str()
                .or(s["version"].as_str())
                .unwrap_or(""),
        );
        if matches!(block, "unsigned" | "location") {
            text.push(' ');
            text.push_str(&self.translated(if block == "unsigned" {
                "update.unsignedBlocked"
            } else {
                "update.locationBlocked"
            }));
        }
        text
    }
}

fn prompt_update(
    service: backchat_core::app_update::AppUpdater,
    zh: bool,
    window: &mut Window,
    cx: &mut App,
) {
    if crate::quit_coordinator::pending(cx) {
        service.finish_prompt();
        return;
    }
    let state = service.snapshot();
    let version = state["available"]["version"]
        .as_str()
        .or(state["version"].as_str())
        .unwrap_or("");
    let message = if zh {
        format!("更新到 {version}？")
    } else {
        format!("Update to {version}?")
    };
    let detail = if zh {
        "Backchat 会退出，并由系统安装程序替换 /Applications 里的 Backchat.app。正在运行的 Agent 会停止，本地控制服务会关闭。"
    } else {
        "Backchat will quit and the system updater will replace Backchat.app in /Applications. Running agents will stop, and the local control socket will close."
    };
    let auto = std::env::var("BACKCHAT_UPDATE_E2E").as_deref() == Ok("1")
        && std::env::var("BACKCHAT_UPDATE_ACCEPT").as_deref() == Ok("1");
    let answer = if auto {
        None
    } else {
        Some(window.prompt(
            PromptLevel::Info,
            &message,
            Some(detail),
            &[
                PromptButton::cancel(if zh { "稍后" } else { "Later" }),
                PromptButton::ok(if zh {
                    "重启并更新"
                } else {
                    "Restart and update"
                }),
            ],
            cx,
        ))
    };
    cx.spawn(async move |cx| {
        let approved = if let Some(answer) = answer {
            answer.await.ok() == Some(1)
        } else {
            true
        };
        if !approved {
            service.finish_prompt();
            return;
        }
        let install = service.clone();
        let result = cx
            .background_executor()
            .spawn(async move { install.install_confirmed() })
            .await;
        service.finish_prompt();
        if result.is_ok() {
            let _ = cx.update(|cx| cx.quit());
        }
    })
    .detach();
}
