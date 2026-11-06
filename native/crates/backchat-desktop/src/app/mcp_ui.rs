//! Native form counterpart of pages/settings/McpServers.tsx.
use super::*;
struct Pair {
    id: String,
    name: Entity<TextInput>,
    value: Entity<TextInput>,
    secret: bool,
    reveal: bool,
}
pub(super) struct McpSettings {
    editing: Option<Value>,
    kind: String,
    name: Entity<TextInput>,
    url: Entity<TextInput>,
    command: Entity<TextInput>,
    args: Entity<TextInput>,
    pairs: Vec<Pair>,
    error: Option<String>,
}
impl McpSettings {
    pub fn new(cx: &mut Context<Backchat>) -> Self {
        let name = cx.new(|cx| TextInput::new("Linear", false, cx));
        let url = cx.new(|cx| TextInput::new("https://example.com/mcp", false, cx));
        let command = cx.new(|cx| TextInput::new("npx", false, cx));
        let args = cx.new(|cx| {
            let mut i = TextInput::new(
                "-y\n@modelcontextprotocol/server-filesystem\n/tmp",
                true,
                cx,
            );
            i.min_height = 64.;
            i.enter_inserts_newline = true;
            i
        });
        for input in [&name, &url, &command, &args] {
            cx.subscribe(input, |s, _, event, cx| {
                if matches!(event, InputEvent::Submit { .. }) {
                    s.save_mcp(cx);
                } else {
                    cx.notify();
                }
            })
            .detach();
        }
        Self {
            editing: None,
            kind: "http".into(),
            name,
            url,
            command,
            args,
            pairs: vec![],
            error: None,
        }
    }
    pub fn apply_theme(&self, t: Theme, cx: &mut Context<Backchat>) {
        for input in [&self.name, &self.url, &self.command, &self.args]
            .into_iter()
            .chain(self.pairs.iter().flat_map(|p| [&p.name, &p.value]))
        {
            input.update(cx, |i, cx| {
                i.foreground = t.fg;
                i.hint = t.subtle;
                i.font_size = 12.;
                cx.notify()
            });
        }
    }
    fn form(&self, cx: &App) -> Value {
        json!({"type":self.kind,"name":self.name.read(cx).text(),"url":self.url.read(cx).text(),"command":self.command.read(cx).text(),"argsText":self.args.read(cx).text(),"pairs":self.pairs.iter().map(|p|json!({"name":p.name.read(cx).text(),"value":p.value.read(cx).text()})).collect::<Vec<_>>()})
    }
}
impl Backchat {
    fn edit_mcp(&mut self, initial: Value, w: &mut Window, cx: &mut Context<Self>) {
        let form = backchat_core::mcp_form::initial(if initial.is_null() {
            None
        } else {
            Some(&initial)
        });
        self.mcp_settings.editing = Some(initial);
        self.mcp_settings.error = None;
        self.mcp_settings.kind = form["type"].as_str().unwrap_or("http").into();
        for (input, key) in [
            (&self.mcp_settings.name, "name"),
            (&self.mcp_settings.url, "url"),
            (&self.mcp_settings.command, "command"),
            (&self.mcp_settings.args, "argsText"),
        ] {
            input.update(cx, |i, cx| {
                i.set_text(form[key].as_str().unwrap_or("").to_string(), cx)
            });
        }
        self.mcp_settings.pairs.clear();
        for pair in form["pairs"].as_array().into_iter().flatten() {
            self.add_mcp_pair(Some(pair), cx);
        }
        self.mcp_settings.apply_theme(self.theme, cx);
        w.focus(&self.mcp_settings.name.read(cx).focus);
        cx.notify();
    }
    fn add_mcp_pair(&mut self, initial: Option<&Value>, cx: &mut Context<Self>) {
        let name = cx.new(|cx| {
            TextInput::new(
                if self.mcp_settings.kind == "stdio" {
                    "ANTHROPIC_API_KEY"
                } else {
                    "Authorization"
                },
                false,
                cx,
            )
        });
        let value = cx.new(|cx| TextInput::new("Value", false, cx));
        let secret = initial.is_some_and(|p| p["secret"] == true);
        if let Some(initial) = initial {
            name.update(cx, |i, cx| {
                i.set_text(initial["name"].as_str().unwrap_or("").to_string(), cx)
            });
            value.update(cx, |i, cx| {
                i.masked = secret;
                i.set_text(initial["value"].as_str().unwrap_or("").to_string(), cx)
            });
        }
        cx.subscribe(&name, |s, _, event, cx| {
            if matches!(event, InputEvent::Submit { .. }) {
                s.save_mcp(cx);
            } else {
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&value, |s, _, event, cx| {
            if matches!(event, InputEvent::Submit { .. }) {
                s.save_mcp(cx);
            } else {
                cx.notify();
            }
        })
        .detach();
        self.mcp_settings.pairs.push(Pair {
            id: Uuid::new_v4().to_string(),
            name,
            value,
            secret,
            reveal: false,
        });
        self.mcp_settings.apply_theme(self.theme, cx);
        cx.notify();
    }
    fn save_mcp(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = self.mcp_settings.editing.as_ref() else {
            return;
        };
        let form = self.mcp_settings.form(cx);
        let mut n = Uuid::new_v4().as_u128() % 36u128.pow(4);
        let mut suffix = String::new();
        for _ in 0..4 {
            suffix.push(char::from_digit((n % 36) as u32, 36).unwrap());
            n /= 36;
        }
        let Some(server) = backchat_core::mcp_form::build(&form, editing["id"].as_str(), &suffix)
        else {
            return;
        };
        let mut list = self.config["mcp_servers"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if let Some(id) = editing["id"].as_str() {
            for row in &mut list {
                if row["id"] == id {
                    *row = server.clone();
                }
            }
        } else {
            list.push(server);
        }
        self.mcp_settings.error = None;
        if let Some(settings) = &mut self.settings {
            match settings.patch(json!({"mcp_servers":list})) {
                Ok(config) => {
                    self.config = config;
                    self.mcp_settings.editing = None;
                    self.apply_theme(cx)
                }
                Err(e) => {
                    self.mcp_settings.error = Some(format!("Could not save MCP server: {e:#}"))
                }
            }
        }
        cx.notify();
    }
    fn remove_mcp(&mut self, id: &str, cx: &mut Context<Self>) {
        let list: Vec<_> = self.config["mcp_servers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["id"] != id)
            .cloned()
            .collect();
        self.patch(json!({"mcp_servers":list}), cx);
    }
    fn mcp_input(&self, input: Entity<TextInput>, multiline: bool) -> Div {
        div()
            .w_full()
            .when(multiline, |d| d.min_h(px(64.)).py_2())
            .when(!multiline, |d| d.h(px(28.)))
            .rounded_md()
            .border_1()
            .border_color(self.theme.border)
            .bg(self.theme.bg)
            .px_2()
            .child(input)
    }
    fn mcp_field(&self, label: &str, input: Entity<TextInput>, multiline: bool) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(self.theme.muted)
                    .child(label.to_string()),
            )
            .child(self.mcp_input(input, multiline))
    }
    pub(super) fn render_mcp_settings(&self, cx: &Context<Self>) -> Div {
        let l = self.layout();
        let state = &self.mcp_settings;
        let mut content = div()
            .max_w(px(l.px(800.)))
            .w_full()
            .mx_auto()
            .text_size(px(l.px(12.)))
            .flex()
            .flex_col()
            .gap(px(l.px(32.)));
        let mut heading=div().flex().items_start().gap_3().child(div().flex_1().child(div().text_size(px(l.px(24.))).letter_spacing(px(l.px(-0.48))).font_weight(FontWeight::MEDIUM).child(self.tr("MCP servers","MCP 服务器"))).child(div().mt_2().text_size(px(12.)).text_color(self.theme.muted).child("Tools & data sources every chat session connects to. Forwarded verbatim to session/new.")));
        if state.editing.is_none() {
            heading = heading.child(
                self.button("add-mcp", "+ Add server")
                    .bg(self.theme.fg)
                    .text_color(self.theme.bg)
                    .on_click(cx.listener(|s, _, w, cx| s.edit_mcp(Value::Null, w, cx))),
            );
        }
        content = content.child(heading);
        if let Some(editing) = &state.editing {
            let stdio = state.kind == "stdio";
            let valid = backchat_core::mcp_form::valid(&state.form(cx));
            let mut form = div()
                .p_3()
                .flex()
                .flex_col()
                .gap_3()
                .rounded_xl()
                .border_1()
                .border_color(self.theme.border)
                .bg(self.theme.panel);
            form = form.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(if editing.is_null() {
                                "Add MCP server".into()
                            } else {
                                format!("Edit {}", editing["name"].as_str().unwrap_or(""))
                            }),
                    )
                    .child(self.button("mcp-cancel-x", "×").on_click(cx.listener(
                        |s, _, _, cx| {
                            s.mcp_settings.editing = None;
                            cx.notify()
                        },
                    ))),
            );
            let mut types = div()
                .flex()
                .gap_1()
                .p_1()
                .rounded_lg()
                .bg(self.theme.bubble);
            for kind in ["http", "sse", "stdio"] {
                types = types.child(
                    self.button(format!("mcp-type-{kind}"), kind.to_uppercase())
                        .flex_1()
                        .justify_center()
                        .when(state.kind == kind, |d| d.bg(self.theme.panel))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.mcp_settings.kind = kind.into();
                            s.mcp_settings.url.update(cx, |i, cx| {
                                i.placeholder = if kind == "sse" {
                                    "https://example.com/mcp/sse"
                                } else {
                                    "https://example.com/mcp"
                                }
                                .into();
                                cx.notify()
                            });
                            cx.notify()
                        })),
                );
            }
            form = form
                .child(
                    div()
                        .child(
                            div()
                                .mb_1()
                                .text_size(px(11.))
                                .text_color(self.theme.muted)
                                .child("Type"),
                        )
                        .child(types),
                )
                .child(self.mcp_field("Name", state.name.clone(), false));
            if stdio {
                form = form
                    .child(self.mcp_field("Command", state.command.clone(), false))
                    .child(self.mcp_field("Args (one per line)", state.args.clone(), true));
            } else {
                form = form.child(self.mcp_field("URL", state.url.clone(), false));
            }
            let mut pairs =
                div().flex().flex_col().gap_1().child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_size(px(11.)).text_color(self.theme.muted).child(
                            if stdio {
                                "Environment variables"
                            } else {
                                "Headers"
                            },
                        ))
                        .child(
                            self.button("mcp-add-pair", "+ Add")
                                .on_click(cx.listener(|s, _, _, cx| s.add_mcp_pair(None, cx))),
                        ),
                );
            if state.pairs.is_empty() {
                pairs = pairs.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .bg(self.theme.bubble)
                        .text_size(px(11.))
                        .text_color(self.theme.subtle)
                        .child(if stdio {
                            "No environment variables configured."
                        } else {
                            "No headers configured."
                        }),
                );
            }
            for pair in &state.pairs {
                let remove = pair.id.clone();
                let toggle = pair.id.clone();
                let reveal = pair.id.clone();
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(self.mcp_input(pair.name.clone(), false).w(relative(0.33)))
                    .child(self.mcp_input(pair.value.clone(), false).flex_1().min_w_0());
                if pair.secret {
                    row = row.child(
                        self.button(
                            format!("mcp-reveal-{}", pair.id),
                            if pair.reveal { "◉" } else { "◎" },
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if let Some(pair) =
                                s.mcp_settings.pairs.iter_mut().find(|p| p.id == reveal)
                            {
                                pair.reveal = !pair.reveal;
                                pair.value.update(cx, |i, cx| {
                                    i.masked = pair.secret && !pair.reveal;
                                    cx.notify()
                                });
                            }
                            cx.notify()
                        })),
                    );
                }
                row = row
                    .child(
                        self.button(format!("mcp-secret-{}", pair.id), "KEY")
                            .text_size(px(11.))
                            .when(!pair.secret, |d| d.text_color(self.theme.subtle))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if let Some(pair) =
                                    s.mcp_settings.pairs.iter_mut().find(|p| p.id == toggle)
                                {
                                    pair.secret = !pair.secret;
                                    pair.value.update(cx, |i, cx| {
                                        i.masked = pair.secret && !pair.reveal;
                                        cx.notify()
                                    });
                                }
                                cx.notify()
                            })),
                    )
                    .child(
                        self.button(format!("mcp-remove-{}", pair.id), "×")
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.mcp_settings.pairs.retain(|p| p.id != remove);
                                cx.notify()
                            })),
                    );
                pairs = pairs.child(row);
            }
            form = form.child(pairs).child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(self.button("mcp-cancel", "Cancel").on_click(cx.listener(
                        |s, _, _, cx| {
                            s.mcp_settings.editing = None;
                            cx.notify()
                        },
                    )))
                    .child(
                        self.button(
                            "mcp-save",
                            if editing.is_null() {
                                "Add server"
                            } else {
                                "Save changes"
                            },
                        )
                        .bg(self.theme.fg)
                        .text_color(self.theme.bg)
                        .when(!valid, |d| d.opacity(0.4))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if valid {
                                s.save_mcp(cx)
                            }
                        })),
                    ),
            );
            if let Some(error) = &state.error {
                form = form.child(
                    div()
                        .text_size(px(12.))
                        .text_color(self.theme.danger)
                        .child(error.clone()),
                );
            }
            content = content.child(form);
        } else {
            let servers = self.config["mcp_servers"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let mut list = div()
                .rounded_xl()
                .border_1()
                .border_color(self.theme.border)
                .bg(self.theme.panel)
                .overflow_hidden();
            if servers.is_empty() {
                list = list.child(
                    div()
                        .p_5()
                        .text_center()
                        .text_size(px(12.))
                        .text_color(self.theme.muted)
                        .child("No MCP servers configured yet."),
                );
            }
            for (index, server) in servers.iter().enumerate() {
                let edit = server.clone();
                let remove = server["id"].as_str().unwrap_or("").to_string();
                let summary = if server["type"] == "stdio" {
                    format!(
                        "{} {}",
                        server["command"].as_str().unwrap_or(""),
                        server["args"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" ")
                    )
                } else {
                    server["url"].as_str().unwrap_or("").to_string()
                };
                list =
                    list.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_h(px(40.))
                            .px_3()
                            .py_2()
                            .when(index > 0, |d| {
                                d.border_t_1().border_color(self.theme.border)
                            })
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .bg(self.theme.bubble)
                                    .text_size(px(11.))
                                    .child(server["type"].as_str().unwrap_or("").to_uppercase()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(server["name"].as_str().unwrap_or("").to_string()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family("Menlo")
                                    .text_size(px(11.))
                                    .text_color(self.theme.subtle)
                                    .child(summary),
                            )
                            .child(self.button(format!("mcp-edit-{index}"), "✎").on_click(
                                cx.listener(move |s, _, w, cx| s.edit_mcp(edit.clone(), w, cx)),
                            ))
                            .child(self.button(format!("mcp-delete-{index}"), "×").on_click(
                                cx.listener(move |s, _, _, cx| s.remove_mcp(&remove, cx)),
                            )),
                    );
            }
            content = content.child(list);
        }
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .pt(px(l.shell.page_top))
            .child(
                div()
                    .id("mcp-settings-scroll")
                    .px(px(l.px(32.)))
                    .pt(px(l.px(8.)))
                    .pb(px(l.px(64.)))
                    .size_full()
                    .overflow_y_scroll()
                    .child(content),
            )
    }
}
