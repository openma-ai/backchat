//! ACP broker request sheets. No request is approved without the user's explicit action.
use super::*;
#[derive(Clone)]
struct Field {
    name: String,
    title: String,
    description: String,
    kind: String,
    schema: Value,
    options: Vec<(Value, String)>,
    required: bool,
}
pub(super) struct RequestForm {
    fields: Vec<Field>,
    inputs: HashMap<String, Entity<TextInput>>,
    values: HashMap<String, Value>,
    error: Option<String>,
}
fn key(session: &str, id: &Value) -> String {
    format!("{session}/{id}")
}
fn options(schema: &Value) -> Vec<(Value, String)> {
    if let Some(enums) = schema["enum"].as_array() {
        return enums
            .iter()
            .enumerate()
            .map(|(i, v)| {
                (
                    v.clone(),
                    schema["enumNames"][i]
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| {
                            v.as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| v.to_string())
                        }),
                )
            })
            .collect();
    }
    for field in ["oneOf", "anyOf"] {
        if let Some(choices) = schema[field].as_array() {
            return choices
                .iter()
                .filter_map(|v| {
                    v.get("const").map(|value| {
                        (
                            value.clone(),
                            v["title"]
                                .as_str()
                                .map(str::to_string)
                                .unwrap_or_else(|| value.as_str().unwrap_or("").into()),
                        )
                    })
                })
                .collect();
        }
    }
    vec![]
}
impl Backchat {
    pub(super) fn initialize_request(
        &mut self,
        session: &str,
        id: &Value,
        method: &str,
        params: &Value,
        cx: &mut Context<Self>,
    ) {
        let request_key = key(session, id);
        if self.request_forms.contains_key(&request_key) {
            return;
        }
        let mut fields = vec![];
        if method == "cursor/ask_question" {
            for question in params["questions"].as_array().into_iter().flatten() {
                let name = question["id"].as_str().unwrap_or("").to_string();
                fields.push(Field {
                    name: name.clone(),
                    title: question["prompt"].as_str().unwrap_or(&name).to_string(),
                    description: String::new(),
                    kind: if question["allowMultiple"] == true {
                        "array"
                    } else {
                        "choice"
                    }
                    .into(),
                    schema: question.clone(),
                    options: question["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|o| {
                            (
                                o["id"].clone(),
                                o["label"].as_str().unwrap_or("").to_string(),
                            )
                        })
                        .collect(),
                    required: true,
                });
            }
        } else if method == "elicitation/create" {
            let schema = &params["requestedSchema"];
            for (name, field) in schema["properties"].as_object().into_iter().flatten() {
                let kind = field["type"].as_str().unwrap_or("string");
                let opts = options(if kind == "array" {
                    &field["items"]
                } else {
                    field
                });
                fields.push(Field {
                    name: name.clone(),
                    title: field["title"].as_str().unwrap_or(name).into(),
                    description: field["description"].as_str().unwrap_or("").into(),
                    kind: if !opts.is_empty() && kind != "array" {
                        "choice"
                    } else {
                        kind
                    }
                    .into(),
                    schema: field.clone(),
                    options: opts,
                    required: schema["required"]
                        .as_array()
                        .is_some_and(|r| r.iter().any(|r| r == name)),
                });
            }
        }
        let mut inputs = HashMap::new();
        let mut values = HashMap::new();
        for field in &fields {
            if let Some(default) = field.schema.get("default") {
                values.insert(field.name.clone(), default.clone());
            }
            if matches!(field.kind.as_str(), "string" | "number" | "integer") {
                let value = field.schema["default"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_default();
                let theme = self.theme;
                let input = cx.new(|cx| {
                    let mut i = TextInput::new("", false, cx);
                    i.foreground = theme.fg;
                    i.hint = theme.subtle;
                    i.set_text(value, cx);
                    i
                });
                cx.subscribe(&input, |_, _, _, cx| cx.notify()).detach();
                inputs.insert(field.name.clone(), input);
            }
        }
        self.request_forms.insert(
            request_key,
            RequestForm {
                fields,
                inputs,
                values,
                error: None,
            },
        );
    }
    fn resolve_request(&mut self, id: &Value, result: Value, cx: &mut Context<Self>) {
        self.command(Command::Reply {
            local_id: self.native_callback_owner(&self.active),
            request_id: id.clone(),
            result,
        });
        if let Some(chat) = self.chats.get_mut(&self.active) {
            chat.requests.retain(|(i, _, _)| i != id)
        }
        self.request_forms.remove(&key(&self.active, id));
        cx.notify();
    }
    fn submit_request(&mut self, id: &Value, method: &str, cx: &mut Context<Self>) {
        let Some(form) = self.request_forms.get_mut(&key(&self.active, id)) else {
            return;
        };
        let mut content = serde_json::Map::new();
        for field in &form.fields {
            let value = if let Some(input) = form.inputs.get(&field.name) {
                let text = input.read(cx).text();
                if text.trim().is_empty() {
                    None
                } else if matches!(field.kind.as_str(), "number" | "integer") {
                    match text.parse::<f64>() {
                        Ok(n) if n.is_finite() && (field.kind != "integer" || n.fract() == 0.) => {
                            Some(json!(n))
                        }
                        _ => {
                            form.error =
                                Some("Complete the required fields with valid values.".into());
                            cx.notify();
                            return;
                        }
                    }
                } else {
                    Some(json!(text))
                }
            } else {
                form.values.get(&field.name).cloned()
            };
            let empty = value
                .as_ref()
                .is_none_or(|v| v.is_null() || v.as_array().is_some_and(|a| a.is_empty()));
            // Optional other answers replace a required single choice in the original broker form.
            let has_other = form
                .inputs
                .get(&format!("{}__other", field.name))
                .is_some_and(|i| !i.read(cx).text().trim().is_empty());
            if field.required && empty && !has_other {
                form.error = Some("Complete the required fields with valid values.".into());
                cx.notify();
                return;
            }
            if let Some(value) = value {
                if let Some(n) = value.as_f64() {
                    let min = field.schema["minimum"].as_f64();
                    let max = field.schema["maximum"].as_f64();
                    if min.is_some_and(|m| n < m) || max.is_some_and(|m| n > m) {
                        form.error = Some(format!("{} is outside the allowed range.", field.title));
                        cx.notify();
                        return;
                    }
                }
                if let Some(text) = value.as_str() {
                    if field.schema["minLength"]
                        .as_u64()
                        .is_some_and(|m| text.chars().count() < m as usize)
                        || field.schema["maxLength"]
                            .as_u64()
                            .is_some_and(|m| text.chars().count() > m as usize)
                    {
                        form.error = Some(format!("{} has an invalid length.", field.title));
                        cx.notify();
                        return;
                    }
                }
                content.insert(field.name.clone(), value);
            }
        }
        let result = if method == "cursor/ask_question" {
            json!({"outcome":{"outcome":"answered","answers":form.fields.iter().map(|f|{let v=content.get(&f.name).cloned().unwrap_or(Value::Null);json!({"questionId":f.name,"selectedOptionIds":if v.is_array(){v}else{json!([v])}})}).collect::<Vec<_>>()}})
        } else {
            json!({"action":"accept","content":content})
        };
        self.resolve_request(id, result, cx);
    }
    pub(super) fn request_panel(
        &self,
        id: Value,
        method: &str,
        params: &Value,
        cx: &Context<Self>,
    ) -> Div {
        self.request_panel_for(&self.active, id, method, params, cx)
    }
    pub(super) fn request_panel_for(
        &self,
        session: &str,
        id: Value,
        method: &str,
        params: &Value,
        cx: &Context<Self>,
    ) -> Div {
        let request_key = key(session, &id);
        let title = match method {
            "session/request_permission" => params["toolCall"]["title"]
                .as_str()
                .unwrap_or("Permission required"),
            "fs/write_text_file" => self.tr("Write outside workspace?", "写入工作区外的文件？"),
            "cursor/create_plan" => params["name"].as_str().unwrap_or("Review plan"),
            _ => params["message"]
                .as_str()
                .or(params["title"].as_str())
                .unwrap_or("The agent needs your input."),
        };
        let cancel_id = id.clone();
        let cancel_method = method.to_string();
        let mut panel = div()
            .p_4()
            .rounded_xl()
            .border_1()
            .border_color(self.theme.border)
            .bg(self.theme.panel)
            .text_size(px(12.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(14.))
                            .child(title.to_string()),
                    )
                    .child(self.button("request-close", "×").on_click(request_listener(
                        cx,
                        session,
                        move |s, _, _, cx| {
                            let result = match cancel_method.as_str() {
                                "session/request_permission"
                                | "cursor/create_plan"
                                | "cursor/ask_question" => {
                                    json!({"outcome":{"outcome":"cancelled"}})
                                }
                                "fs/write_text_file" => json!({"approved":false}),
                                _ => json!({"action":"cancel"}),
                            };
                            s.resolve_request(&cancel_id, result, cx)
                        },
                    ))),
            );
        if method == "session/request_permission" {
            if let Some(raw) = params["toolCall"].get("rawInput") {
                panel = panel.child(
                    div()
                        .id("permission-preview")
                        .max_h(px(180.))
                        .overflow_y_scroll()
                        .my_3()
                        .text_color(self.theme.muted)
                        .font_family("Menlo")
                        .text_size(px(11.))
                        .child(if raw.is_string() {
                            raw.as_str().unwrap().to_string()
                        } else {
                            serde_json::to_string_pretty(raw).unwrap_or_default()
                        }),
                );
            }
            let mut buttons = div().flex().flex_wrap().justify_end().gap_2().mt_3();
            for (index, option) in params["options"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let option_id = option["optionId"].clone();
                let id = id.clone();
                buttons = buttons.child(
                    self.button(
                        format!("permission-option-{index}"),
                        option["name"].as_str().unwrap_or("Choose").to_string(),
                    )
                    .border_1()
                    .border_color(self.theme.border)
                    .when(
                        option["kind"]
                            .as_str()
                            .is_some_and(|s| s.starts_with("reject_")),
                        |d| d.text_color(self.theme.danger),
                    )
                    .on_click(request_listener(
                        cx,
                        session,
                        move |s, _, _, cx| {
                            s.resolve_request(
                                &id,
                                json!({"outcome":{"outcome":"selected","optionId":option_id}}),
                                cx,
                            )
                        },
                    )),
                );
            }
            return panel.child(buttons);
        }
        if method == "fs/write_text_file" {
            let deny = id.clone();
            let accept = id.clone();
            let content = params["content"].as_str().unwrap_or("");
            return panel
                .child(
                    div()
                        .mt_1()
                        .text_size(px(11.))
                        .text_color(self.theme.muted)
                        .child(params["path"].as_str().unwrap_or("").to_string()),
                )
                .child(
                    div()
                        .id("write-preview")
                        .my_3()
                        .max_h(px(112.))
                        .overflow_y_scroll()
                        .font_family("Menlo")
                        .text_size(px(11.))
                        .child(content.chars().take(5000).collect::<String>()),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(self.theme.subtle)
                        .child(format!("{}B", content.len())),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(self.button("write-deny", self.tr("Deny", "拒绝")).on_click(
                            request_listener(cx, session, move |s, _, _, cx| {
                                s.resolve_request(&deny, json!({"approved":false}), cx)
                            }),
                        ))
                        .child(
                            self.button("write-allow", self.tr("Allow write", "允许写入"))
                                .bg(self.theme.fg)
                                .text_color(self.theme.bg)
                                .on_click(request_listener(cx, session, move |s, _, _, cx| {
                                    s.resolve_request(&accept, json!({"approved":true}), cx)
                                })),
                        ),
                );
        }
        if method == "cursor/create_plan" {
            let accept = id.clone();
            let reject = id.clone();
            return panel
                .child(
                    div()
                        .id("plan-review")
                        .max_h(px(260.))
                        .overflow_y_scroll()
                        .my_3()
                        .child(crate::markdown::render(
                            params["plan"].as_str().unwrap_or(""),
                            self.theme,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            self.button("plan-reject", self.tr("Reject", "拒绝"))
                                .on_click(request_listener(cx, session, move |s, _, _, cx| {
                                    s.resolve_request(
                                        &reject,
                                        json!({"outcome":{"outcome":"rejected"}}),
                                        cx,
                                    )
                                })),
                        )
                        .child(
                            self.button("plan-approve", self.tr("Approve plan", "批准计划"))
                                .bg(self.theme.fg)
                                .text_color(self.theme.bg)
                                .on_click(request_listener(cx, session, move |s, _, _, cx| {
                                    s.resolve_request(
                                        &accept,
                                        json!({"outcome":{"outcome":"accepted"}}),
                                        cx,
                                    )
                                })),
                        ),
                );
        }
        if params["mode"] == "url" {
            let url = params["url"].as_str().unwrap_or("").to_string();
            let accept = id.clone();
            let decline = id.clone();
            return panel
                .child(div().mt_2().text_color(self.theme.muted).child(url.clone()))
                .child(
                    div()
                        .mt_3()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            self.button("url-decline", self.tr("Decline", "拒绝"))
                                .on_click(request_listener(cx, session, move |s, _, _, cx| {
                                    s.resolve_request(&decline, json!({"action":"decline"}), cx)
                                })),
                        )
                        .child(
                            self.button(
                                "url-accept",
                                self.tr("Open external page", "打开外部页面"),
                            )
                            .on_click(request_listener(
                                cx,
                                session,
                                move |s, _, _, cx| {
                                    cx.open_url(&url);
                                    s.resolve_request(&accept, json!({"action":"accept"}), cx)
                                },
                            )),
                        ),
                );
        }
        if let Some(form) = self.request_forms.get(&request_key) {
            let mut fields = div()
                .id("request-fields")
                .max_h(px(340.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_3()
                .my_3();
            for (index, field) in form.fields.iter().enumerate() {
                let mut row = div()
                    .child(div().font_weight(FontWeight::MEDIUM).child(format!(
                        "{}{}",
                        field.title,
                        if field.required { " *" } else { "" }
                    )))
                    .when(!field.description.is_empty(), |d| {
                        d.child(
                            div()
                                .mt_1()
                                .text_size(px(11.))
                                .text_color(self.theme.muted)
                                .child(field.description.clone()),
                        )
                    });
                if let Some(input) = form.inputs.get(&field.name) {
                    row = row.child(
                        div()
                            .mt_2()
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(self.theme.bg)
                            .child(input.clone()),
                    );
                } else if field.kind == "boolean" {
                    let selected = form
                        .values
                        .get(&field.name)
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let name = field.name.clone();
                    let k = request_key.clone();
                    row = row.child(
                        self.button(
                            format!("request-bool-{index}"),
                            if selected { "☑" } else { "☐" },
                        )
                        .on_click(request_listener(
                            cx,
                            session,
                            move |s, _, _, cx| {
                                if let Some(f) = s.request_forms.get_mut(&k) {
                                    f.values.insert(name.clone(), json!(!selected));
                                }
                                cx.notify()
                            },
                        )),
                    );
                } else {
                    for (option_index, (value, label)) in field.options.iter().enumerate() {
                        let value = value.clone();
                        let selected = form.values.get(&field.name).is_some_and(|v| {
                            if field.kind == "array" {
                                v.as_array().is_some_and(|a| a.contains(&value))
                            } else {
                                v == &value
                            }
                        });
                        let field_name = field.name.clone();
                        let multiple = field.kind == "array";
                        let k = request_key.clone();
                        row = row.child(
                            self.button(
                                format!("request-choice-{index}-{option_index}"),
                                format!(
                                    "{}  {label}",
                                    if selected {
                                        "✓"
                                    } else {
                                        if multiple { "□" } else { "○" }
                                    }
                                ),
                            )
                            .mt_1()
                            .w_full()
                            .py_2()
                            .bg(self.theme.bg)
                            .on_click(request_listener(
                                cx,
                                session,
                                move |s, _, _, cx| {
                                    if let Some(f) = s.request_forms.get_mut(&k) {
                                        if multiple {
                                            let mut values = f
                                                .values
                                                .get(&field_name)
                                                .and_then(Value::as_array)
                                                .cloned()
                                                .unwrap_or_default();
                                            if values.contains(&value) {
                                                values.retain(|v| v != &value)
                                            } else {
                                                values.push(value.clone());
                                            }
                                            f.values.insert(field_name.clone(), json!(values));
                                        } else {
                                            f.values.insert(field_name.clone(), value.clone());
                                        }
                                    }
                                    cx.notify()
                                },
                            )),
                        );
                    }
                }
                fields = fields.child(row);
            }
            panel = panel.child(fields);
            if let Some(error) = &form.error {
                panel = panel.child(div().text_color(self.theme.danger).child(error.clone()));
            }
        }
        let decline = id.clone();
        let decline_kind = method.to_string();
        let submit = id.clone();
        let kind = method.to_string();
        panel.child(
            div()
                .mt_3()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    self.button("form-decline", self.tr("Decline", "拒绝"))
                        .on_click(request_listener(cx, session, move |s, _, _, cx| {
                            s.resolve_request(
                                &decline,
                                if decline_kind == "cursor/ask_question" {
                                    json!({"outcome":{"outcome":"skipped"}})
                                } else {
                                    json!({"action":"decline"})
                                },
                                cx,
                            )
                        })),
                )
                .child(
                    self.button("form-submit", self.tr("Submit", "提交"))
                        .bg(self.theme.fg)
                        .text_color(self.theme.bg)
                        .on_click(request_listener(cx, session, move |s, _, _, cx| {
                            s.submit_request(&submit, &kind, cx)
                        })),
                ),
        )
    }
}

fn request_listener<E: 'static>(
    cx: &Context<Backchat>,
    session: &str,
    action: impl Fn(&mut Backchat, &E, &mut Window, &mut Context<Backchat>) + 'static,
) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    let session = session.to_string();
    cx.listener(move |s, event, w, cx| {
        let original = std::mem::replace(&mut s.active, session.clone());
        action(s, event, w, cx);
        s.active = original;
    })
}
