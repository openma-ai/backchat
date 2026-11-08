//! Original shared AgentAuthSetupPanel: grouped search never changes the selected credential draft.
use super::*;
fn kind(method: &Value) -> usize {
    auth_method_order(method)
}
fn label(method: &Value) -> &str {
    method["name"]
        .as_str()
        .or(method["id"].as_str())
        .unwrap_or("")
}
impl Backchat {
    fn auth_observation(&self, id: &str) -> Value {
        let mut value = self
            .agent_setup
            .inspections
            .get(id)
            .map(|i| i.auth.clone())
            .unwrap_or(json!({}));
        if self.composer_auth_ui.agent.as_deref() == Some(id) {
            if let Some(overlay) = self
                .composer_auth_ui
                .session
                .as_ref()
                .and_then(|s| self.chats.get(s))
                .and_then(|c| c.auth_state.auth.as_ref())
                .and_then(Value::as_object)
            {
                for (k, v) in overlay {
                    if k != "methods" || !v.is_null() {
                        value[k] = v.clone();
                    }
                }
            }
        }
        value
    }
    pub(super) fn auth_methods(&self, id: &str) -> Vec<Value> {
        self.auth_observation(id)["methods"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }
    fn visible_auth_methods(&self, id: &str, cx: &App) -> Vec<Value> {
        let query = self
            .agent_setup
            .auth_search
            .read(cx)
            .text()
            .trim()
            .to_lowercase();
        let mut methods = self
            .auth_methods(id)
            .into_iter()
            .filter(|m| {
                query.is_empty()
                    || format!(
                        "{}\n{}\n{}\n{}",
                        label(m),
                        m["id"].as_str().unwrap_or(""),
                        m["description"].as_str().unwrap_or(""),
                        ["oauth", "api-key", "gateway", "terminal"][kind(m)]
                    )
                    .to_lowercase()
                    .contains(&query)
            })
            .collect::<Vec<_>>();
        methods.sort_by_key(kind);
        methods
    }
    fn pick_auth_method(&mut self, id: &str, method: &str, cx: &mut Context<Self>) {
        if self
            .agent_setup
            .busy
            .get(id)
            .is_some_and(|v| v != "inspect")
        {
            return;
        }
        if let Some(old) = self.agent_setup.methods.insert(id.into(), method.into()) {
            if old != method {
                self.agent_setup
                    .credentials
                    .retain(|key, _| !key.starts_with(&format!("{id}/{old}/")));
            }
        }
        self.prepare_auth_fields(id, cx);
        cx.notify();
    }
    pub(super) fn navigate_auth_methods(
        &mut self,
        delta: isize,
        edge: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.agent_setup.selected.clone() else {
            return;
        };
        let rows = self.visible_auth_methods(&id, cx);
        if rows.is_empty() {
            return;
        }
        let current = self.agent_setup.methods.get(&id);
        let index = rows
            .iter()
            .position(|v| v["id"].as_str() == current.map(String::as_str))
            .unwrap_or(0);
        let next = edge
            .map(|end| if end { rows.len() - 1 } else { 0 })
            .unwrap_or_else(|| (index as isize + delta).rem_euclid(rows.len() as isize) as usize);
        self.pick_auth_method(&id, rows[next]["id"].as_str().unwrap_or(""), cx);
        self.agent_setup.auth_scroll.scroll_to_item(next);
    }
    pub(super) fn submit_auth_panel(&mut self, id: String, cx: &mut Context<Self>) {
        if self
            .agent_setup
            .busy
            .get(&id)
            .is_some_and(|v| v != "inspect")
            || self.composer_auth_ui.reconnecting
        {
            return;
        }
        let methods = self.auth_methods(&id);
        let selected = self.agent_setup.methods.get(&id);
        let Some(method) = methods
            .iter()
            .find(|m| m["id"].as_str() == selected.map(String::as_str))
        else {
            return;
        };
        let mid = method["id"].as_str().unwrap_or("");
        let vars = method["vars"].as_array().cloned().unwrap_or_default();
        let values = vars
            .iter()
            .map(|v| {
                let name = v["name"].as_str().unwrap_or("");
                let value = self
                    .agent_setup
                    .credentials
                    .get(&format!("{id}/{mid}/{name}"))
                    .map(|i| i.read(cx).text())
                    .unwrap_or_default();
                (name.to_string(), value)
            })
            .collect::<BTreeMap<_, _>>();
        if method["form"] == "fields"
            && vars.iter().any(|v| {
                v["optional"] != true
                    && values
                        .get(v["name"].as_str().unwrap_or(""))
                        .is_none_or(|v| v.trim().is_empty())
            })
        {
            return;
        }
        if method["type"] != "env_var" {
            if let Some(session) = self.composer_auth_ui.session.clone() {
                self.composer_auth_ui
                    .authentication_sessions
                    .insert(id.clone(), session);
            }
            self.composer_auth_ui.waiting = true;
            self.composer_auth_ui.error = None;
            self.authenticate_agent(id, cx);
            return;
        }
        let mut rows = self.config["agents"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let existing = rows
            .iter()
            .find(|a| a["id"] == id)
            .cloned()
            .unwrap_or(json!({}));
        let mut env = existing["env"].as_array().cloned().unwrap_or_default();
        env.retain(|v| !values.contains_key(v["name"].as_str().unwrap_or("")));
        env.extend(
            values
                .into_iter()
                .filter(|(_, v)| !v.is_empty())
                .map(|(name, value)| json!({"name":name,"value":value})),
        );
        rows.retain(|v| v["id"] != id);
        let mut row = json!({"id":id,"env":env});
        for key in [
            "enabled",
            "label_override",
            "command_override",
            "args_override",
        ] {
            if let Some(value) = existing
                .get(key)
                .filter(|v| !v.is_null() && **v != false && **v != "")
            {
                row[key] = value.clone();
            }
        }
        if !env.is_empty() || row.as_object().is_some_and(|o| o.len() > 2) {
            rows.push(row);
        }
        let patch = json!({"agents":rows});
        let result = self
            .settings
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Settings store is unavailable"))
            .and_then(|settings| settings.patch(patch));
        match result {
            Ok(config) => {
                self.config = config;
                self.agents = discover_agents(&self.root, &self.config);
                if self.composer_auth_ui.agent.as_deref() == Some(&id) {
                    if let Some(session) = self.composer_auth_ui.session.clone() {
                        if session.starts_with("draft") {
                            self.chats.entry(session).or_default().auth_state.clear();
                            self.composer_auth_ui.agent = None;
                            self.composer_auth_ui.session = None;
                            self.close_agent_auth();
                        } else {
                            self.composer_auth_ui.reconnect_requested = Some(session);
                            self.composer_auth_ui.reconnecting = true;
                        }
                    }
                } else {
                    self.agent_setup.selected = None;
                }
                self.inspect_agent(id, cx);
            }
            Err(error) => {
                self.agent_setup.errors.insert(id, error.to_string());
            }
        }
        cx.notify();
    }
    fn auth_dialog_button(
        &self,
        id: &str,
        label: impl Into<SharedString>,
        accessible: impl Into<String>,
        disabled: bool,
    ) -> Stateful<Div> {
        let t = self.theme;
        let l = self.layout();
        let z = l.scale;
        let border = z.floor().max(1.);
        let primary = id == "auth-start";
        div()
            .id(SharedString::from(id.to_owned()))
            .relative()
            .when(!disabled, |d| d.focusable().tab_stop(true))
            .child(crate::accessibility::marker_outset(
                id.to_owned(),
                accesskit::Role::Button,
                accessible,
                None,
                disabled,
                border,
            ))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .h(px(l.px(28.)))
            .px(px(l.px(8.)))
            .border(px(border))
            .border_color(rgba(0))
            .rounded(px(l.px(8.)))
            .text_size(px(l.px(12.)))
            .line_height(px(l.px(16.)))
            .font_weight(FontWeight::MEDIUM)
            .child(crate::backdrop::button_surface(
                t,
                l.px(8.),
                border,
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
                    .focus_visible(move |d| d.border_color(t.control.focus_ring))
            })
            .child(crate::backdrop::button_focus_ring_scaled(
                t.control.focus_ring,
                l.px(8.),
                disabled,
                z,
            ))
            .child(self.auth_scroll_marker(format!("button-{id}"), None, None))
            .child(label.into())
    }
    pub(super) fn render_auth_setup_panel(&self, agent: &AgentInfo, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let l = self.layout();
        let z = l.scale;
        let border = z.floor().max(1.);
        let id = agent.id.clone();
        let methods = self.auth_methods(&id);
        let selected = self
            .agent_setup
            .methods
            .get(&id)
            .map(String::as_str)
            .unwrap_or("");
        let method = methods.iter().find(|v| v["id"] == selected);
        let busy = self
            .agent_setup
            .busy
            .get(&id)
            .is_some_and(|v| v != "inspect")
            || self.composer_auth_ui.reconnecting;
        let waiting =
            self.composer_auth_ui.agent.as_deref() == Some(&id) && self.composer_auth_ui.waiting;
        let is_env = method.is_some_and(|v| v["type"] == "env_var");
        let fields = method.is_some_and(|v| v["form"] == "fields");
        let required_filled = method.is_none_or(|m| {
            m["vars"].as_array().into_iter().flatten().all(|v| {
                v["optional"] == true
                    || self
                        .agent_setup
                        .credentials
                        .get(&format!(
                            "{id}/{selected}/{}",
                            v["name"].as_str().unwrap_or("")
                        ))
                        .is_some_and(|i| !i.read(cx).text().trim().is_empty())
            })
        });
        let wide = self.viewport_width / z >= 640.;
        let mut body = div()
            .flex()
            .min_h_0()
            .when(!wide, |d| d.flex_col())
            .border_t(px(border))
            .border_color(t.border.opacity(0.6));
        if methods.len() > 1 {
            let menu = div()
                .when(wide, |d| d.w(relative(0.575)))
                .when(!wide, |d| d.w_full())
                .min_w_0()
                .flex_shrink_0()
                .border(px(border))
                .border_color(t.border)
                .p_1()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(l.px(36.)))
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_color(t.subtle)
                        .child(icon("search.svg", l.px(14.)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.agent_setup.auth_search.clone()),
                        ),
                );
            let mut list = div()
                .id("auth-method-list")
                .max_h(px(l.px(288.)))
                .overflow_y_scroll()
                .track_scroll(&self.agent_setup.auth_scroll);
            let rows = self.visible_auth_methods(&id, cx);
            for k in 0..4 {
                let group_rows = rows.iter().filter(|row| kind(row) == k).collect::<Vec<_>>();
                if group_rows.is_empty() {
                    continue;
                }
                let mut group = div().p_1().child(
                    div()
                        .px_2()
                        .py(px(l.px(6.)))
                        .text_size(px(l.px(12.)))
                        .line_height(px(l.px(16.)))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.muted)
                        .child(self.translated(
                            [
                                "auth.group.oauth",
                                "auth.group.apiKey",
                                "auth.group.gateway",
                                "auth.group.terminal",
                            ][k],
                        )),
                );
                for row in group_rows {
                    let mid = row["id"].as_str().unwrap_or("").to_string();
                    let checked = mid == selected;
                    let target = id.clone();
                    let pick = mid.clone();
                    let mut node = accesskit::Node::new(accesskit::Role::ListBoxOption);
                    node.set_label(label(row).to_string());
                    node.set_selected(checked);
                    if busy {
                        node.set_disabled();
                    }
                    group = group.child(
                        div()
                            .id(ElementId::Name(format!("auth-method-{mid}").into()))
                            .relative()
                            .child(self.auth_scroll_marker(
                                format!("method-{mid}"),
                                None,
                                Some(checked),
                            ))
                            .focusable()
                            .tab_stop(false)
                            .flex()
                            .items_center()
                            .h_auto()
                            .min_h(px(l.px(28.)))
                            .w_full()
                            .justify_start()
                            .px(px(l.px(6.)))
                            .py_1()
                            .gap(px(l.px(6.)))
                            .rounded(px(l.px(8.)))
                            .text_size(px(l.px(14.)))
                            .line_height(px(l.px(20.)))
                            .text_color(t.control.foreground)
                            .when(checked, |d| d.bg(t.surface.selected))
                            .hover(move |style| {
                                style.bg(if checked {
                                    t.surface.selected
                                } else {
                                    t.control.hover
                                })
                            })
                            .when(busy, |d| d.opacity(0.5))
                            .child(crate::accessibility::control_marker(
                                format!("auth-method-{mid}"),
                                node,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(label(row).to_owned()))
                                    .when_some(
                                        row["description"].as_str().map(str::to_owned),
                                        |d, description| {
                                            d.child(
                                                div()
                                                    .mt(px(l.px(2.)))
                                                    .text_size(px(l.px(11.)))
                                                    .line_height(px(l.px(16.)))
                                                    .text_color(t.muted)
                                                    .child(description),
                                            )
                                        },
                                    ),
                            )
                            .child(
                                div()
                                    .size(px(l.px(16.)))
                                    .flex_shrink_0()
                                    .when(checked, |d| d.child(icon("check.svg", l.px(16.)))),
                            )
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if !busy {
                                    s.pick_auth_method(&target, &pick, cx);
                                }
                            })),
                    );
                }
                list = list.child(group);
            }
            if rows.is_empty() {
                list = list.child(
                    div()
                        .py_6()
                        .text_center()
                        .text_size(px(l.px(14.)))
                        .child(self.translated("auth.searchEmpty")),
                );
            }
            body = body.child(menu.child(list));
        }
        let mut detail = div()
            .id("auth-method-detail")
            .when(wide, |d| {
                d.flex_1().max_h(px(l.px(320.))).overflow_y_scroll()
            })
            .when(!wide, |d| d.w_full().flex_shrink_0())
            .min_w_0()
            .px_4()
            .py_3()
            .flex()
            .flex_col()
            .gap_3()
            .when(wide, |d| d.bg(crate::theme::alpha(t.panel, 0.3)));
        if let Some(method) = method {
            detail = detail
                .child(
                    div()
                        .child(
                            div()
                                .text_size(px(l.px(14.)))
                                .font_weight(FontWeight::MEDIUM)
                                .child(label(method).to_owned()),
                        )
                        .when_some(
                            method["description"].as_str().map(str::to_owned),
                            |d, description| {
                                d.child(
                                    div()
                                        .mt_1()
                                        .text_size(px(l.px(12.)))
                                        .line_height(px(l.px(20.)))
                                        .text_color(t.muted)
                                        .child(description),
                                )
                            },
                        ),
                )
                .child(
                    div()
                        .text_size(px(l.px(11.)))
                        .line_height(px(l.px(16.)))
                        .text_color(t.muted)
                        .child(
                            self.translated(if is_env {
                                "auth.envHint"
                            } else if fields {
                                "auth.fieldsHint"
                            } else if method["type"] == "terminal" {
                                "auth.terminalHint"
                            } else {
                                "auth.agentHint"
                            })
                            .replace("{agent}", &agent.label),
                        ),
                );
            if is_env || fields {
                let mut form = div().flex().flex_col().gap_2().flex_shrink_0();
                for variable in method["vars"].as_array().into_iter().flatten() {
                    let name = variable["name"].as_str().unwrap_or("");
                    let label = if is_env {
                        name
                    } else {
                        variable["label"].as_str().unwrap_or(name)
                    };
                    let label = format!(
                        "{label}{}",
                        if variable["optional"] == true {
                            format!(" ({})", self.translated("auth.optional"))
                        } else {
                            String::new()
                        }
                    );
                    if let Some(input) = self
                        .agent_setup
                        .credentials
                        .get(&format!("{id}/{selected}/{name}"))
                    {
                        form = form.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(l.px(11.)))
                                        .line_height(px(l.px(11. * 20. / 14.)))
                                        .text_color(t.muted)
                                        .when(is_env, |d| d.font_family("Menlo"))
                                        .child(label),
                                )
                                .child(
                                    div()
                                        .relative()
                                        .h(px(l.px(32.)))
                                        .flex()
                                        .items_center()
                                        .rounded(px(l.px(8.)))
                                        // The input owns its full border-box geometry, including AX and focus.
                                        .bg(t.bg)
                                        .font_family("Menlo")
                                        .child(input.clone())
                                        .child(self.auth_scroll_marker(
                                            format!("field-{id}-{selected}-{name}"),
                                            Some(input.read(cx).focus.clone()),
                                            None,
                                        ))
                                        .child(crate::backdrop::input_focus_border(
                                            input.read(cx).focus.clone(),
                                            t.fg,
                                            t.control.focus_ring,
                                            l.px(8.),
                                            border,
                                        )),
                                ),
                        );
                    }
                }
                detail = detail.child(form);
            }
            if waiting && !fields {
                detail = detail.child(
                    div()
                        .rounded_lg()
                        .px_2()
                        .py_2()
                        .bg(crate::theme::alpha(t.brand, 0.08))
                        .text_size(px(l.px(11.)))
                        .line_height(px(l.px(16.)))
                        .text_color(t.muted)
                        .child(self.translated("auth.waiting")),
                );
            }
            if let Some(link) = method["link"].as_str() {
                let link = link.to_string();
                detail = detail.child(
                    self.button(
                        "auth-credential-source",
                        self.translated("auth.credentialSource"),
                    )
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&link))),
                );
            }
        } else {
            detail = detail.child(self.translated("auth.noMethods"));
        }
        for (key, terminal) in &self.agent_setup.terminals {
            if terminal.agent == id {
                detail = detail.child(
                    div()
                        .id(ElementId::Name(format!("auth-terminal-{key}").into()))
                        .h(px(l.px(240.)))
                        .child(terminal.view.clone()),
                );
            }
        }
        body = body.child(detail);
        let observation = self.auth_observation(&id);
        let auth = Some(&observation);
        let state = self
            .composer_auth_ui
            .session
            .as_ref()
            .and_then(|session| self.chats.get(session))
            .map(|c| &c.auth_state);
        let logout = state.is_none_or(|s| s.auth_required != Some(true))
            && auth.is_some_and(|v| v["status"] == "configured")
            && (state.is_some_and(|s| s.supports_logout == Some(true))
                || auth.is_some_and(|v| v["supportsLogout"] == true));
        let logout_id = id.clone();
        let submit_id = id.clone();
        let primary = self.translated(if busy {
            if is_env || fields {
                "auth.saving"
            } else {
                "auth.opening"
            }
        } else if is_env || fields {
            "auth.save"
        } else if method.is_some_and(|v| v["type"] == "terminal") {
            if waiting {
                "auth.openAgain"
            } else {
                "auth.openTerminal"
            }
        } else if waiting {
            "auth.continueSignIn"
        } else {
            "auth.continue"
        });
        let error = self
            .composer_auth_ui
            .error
            .as_ref()
            .filter(|_| self.composer_auth_ui.agent.as_deref() == Some(&id))
            .or(self.agent_setup.errors.get(&id));
        div()
            .relative()
            .rounded_xl()
            .overflow_hidden()
            .bg(t.bg)
            .text_size(px(l.px(14.)))
            .line_height(px(l.px(20.)))
            .child(
                div()
                    .pl(px(l.px(20.)))
                    .pr(px(l.px(48.)))
                    .pt(px(l.px(20.)))
                    .pb_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(l.px(16.)))
                            .line_height(px(l.px(16.)))
                            .font_weight(FontWeight::MEDIUM)
                            .child(
                                self.translated("auth.setupTitle")
                                    .replace("{agent}", &agent.label),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(l.px(14.)))
                            .line_height(px(l.px(20.)))
                            .text_color(t.muted)
                            .child(self.translated("auth.setupDescription")),
                    ),
            )
            .child(body)
            .when_some(error.cloned(), |d, e| {
                d.child(
                    div()
                        .mx_4()
                        .mb_3()
                        .p_3()
                        .rounded_md()
                        .bg(crate::theme::alpha(t.danger, 0.08))
                        .text_size(px(l.px(12.)))
                        .text_color(t.danger)
                        .child(e),
                )
            })
            .child(
                div()
                    .border_t(px(border))
                    .border_color(t.border.opacity(0.6))
                    .px_4()
                    .py_3()
                    .flex()
                    .items_center()
                    .gap(px(l.px(6.)))
                    .text_size(px(l.px(12.)))
                    .line_height(px(l.px(16.)))
                    .font_weight(FontWeight::MEDIUM)
                    .when(logout, |d| {
                        d.child(
                            self.auth_dialog_button(
                                "auth-logout",
                                self.translated("auth.logout"),
                                self.translated("auth.logout"),
                                busy,
                            )
                            .on_click(cx.listener(
                                move |s, _, _, cx| {
                                    if !busy {
                                        s.agent_operation(logout_id.clone(), "logout", cx)
                                    }
                                },
                            )),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        self.auth_dialog_button(
                            "auth-close",
                            self.translated("auth.close"),
                            self.translated("auth.close"),
                            false,
                        )
                        .border(px(border))
                        .border_color(rgba(0))
                        .px_2()
                        .text_size(px(l.px(12.)))
                        .font_weight(FontWeight::MEDIUM)
                        .on_click(cx.listener(|s, _, w, cx| {
                            if s.composer_auth_ui.agent.is_some() {
                                s.dismiss_composer_auth(w, cx);
                            } else {
                                s.agent_setup.selected = None;
                                cx.notify();
                            }
                        })),
                    )
                    .when(method.is_some(), |d| {
                        d.child(
                            self.auth_dialog_button(
                                "auth-start",
                                primary.clone(),
                                primary,
                                busy || fields && !required_filled,
                            )
                            .border(px(border))
                            .border_color(rgba(0))
                            .px_2()
                            .text_size(px(l.px(12.)))
                            .font_weight(FontWeight::MEDIUM)
                            .on_click(cx.listener(
                                move |s, _, _, cx| {
                                    if !busy && (!fields || required_filled) {
                                        s.submit_auth_panel(submit_id.clone(), cx)
                                    }
                                },
                            )),
                        )
                    }),
            )
            .when(!busy, |d| {
                d.child(
                    self.auth_dialog_button("auth-dismiss-icon", "", "Close", false)
                        .absolute()
                        .top_2()
                        .right_2()
                        .size(px(l.px(28.)))
                        .p_0()
                        .child(icon("x.svg", l.px(16.)))
                        .on_click(cx.listener(|s, _, w, cx| s.dismiss_composer_auth(w, cx))),
                )
            })
    }
}

impl Backchat {
    pub(in crate::app) fn auth_form_test_snapshot(&self, cx: &App) -> Value {
        let Some(id) = self.agent_setup.selected.as_ref() else {
            return Value::Null;
        };
        let input_metrics=self.agent_setup.credentials.iter().filter(|(key,_)|key.starts_with(&format!("{id}/"))).map(|(key,input)|{let i=input.read(cx);(key.clone(),json!({"fontSize":i.font_size,"lineHeight":i.line_height,"minHeight":i.min_height,"maxHeight":i.max_height}))}).collect::<serde_json::Map<String,Value>>();
        json!({"inputMetrics":input_metrics,"agent":id,"query":self.agent_setup.auth_search.read(cx).text(),"selected":self.agent_setup.methods.get(id),"methods":self.visible_auth_methods(id,cx),"fields":self.agent_setup.credentials.iter().filter(|(key,_)|key.starts_with(&format!("{id}/"))).map(|(key,input)|(key.clone(),json!({"length":input.read(cx).text().encode_utf16().count(),"masked":input.read(cx).masked}))).collect::<serde_json::Map<String,Value>>()})
    }
}

impl AgentSetup {
    pub(in crate::app) fn apply_auth_metrics(
        &self,
        l: LayoutTokens,
        t: Theme,
        cx: &mut Context<Backchat>,
    ) {
        for (input, height) in std::iter::once((&self.auth_search, 28.))
            .chain(self.credentials.values().map(|i| (i, 32.)))
        {
            let padding = if height == 32. {
                l.px(8.) + l.scale.floor().max(1.)
            } else {
                0.
            };
            let current = input.read(cx);
            if current.padding_inline != padding
                || current.font_size != l.px(12.)
                || current.line_height != l.px(16.)
                || current.min_height != l.px(height)
                || current.foreground != t.fg
                || current.hint != t.subtle
            {
                input.update(cx, |i, cx| {
                    i.padding_inline = padding;
                    i.center_single_line = height == 32.;
                    i.font_size = l.px(12.);
                    i.line_height = l.px(16.);
                    i.min_height = l.px(height);
                    i.max_height = l.px(height);
                    i.foreground = t.fg;
                    i.hint = t.subtle;
                    cx.notify();
                });
            }
        }
    }
}
