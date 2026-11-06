//! Source ToolPresentation.tsx / PlanDocumentActivity.tsx / common activity disclosure.
use super::*;
use crate::tool_presentation as presentation;
impl Backchat {
    pub(super) fn translated(&self, key: &str) -> String {
        presentation::translate(key, self.zh())
    }
    fn disclosure(
        &self,
        key: String,
        glyph: &'static str,
        label: String,
        open: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        div()
            .id(ElementId::Name(key.clone().into()))
            .h(px(24.))
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .rounded_md()
            .text_size(px(13.))
            .text_color(t.muted)
            .cursor_pointer()
            .hover(move |d| d.bg(t.control.hover))
            .child(icon(glyph, 14.).text_color(t.muted))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(
                icon(
                    if open {
                        "chevron-down.svg"
                    } else {
                        "chevron-right.svg"
                    },
                    14.,
                )
                .text_color(t.subtle),
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                if !s.expanded.remove(&key) {
                    s.expanded.insert(key.clone());
                }
                cx.notify()
            }))
    }
    pub(super) fn render_activity_sequence(
        &self,
        session: &str,
        index: usize,
        snapshot: &Value,
        segments: &[Value],
        meta: &TurnMeta,
        cx: &Context<Self>,
    ) -> Div {
        let tools = snapshot["tools"].as_array().cloned().unwrap_or_default();
        let streaming = meta.status == "running";
        let filtered = segments.iter().enumerate().collect::<Vec<_>>();
        let mut out = div().flex().flex_col().gap_1();
        let mut cursor = 0;
        while cursor < filtered.len() {
            let (offset, segment) = filtered[cursor];
            if !matches!(segment["kind"].as_str(), Some("tool" | "thought")) {
                out = out.child(self.render_process_segment(
                    session,
                    index + offset,
                    snapshot,
                    segment,
                    meta,
                    cx,
                ));
                cursor += 1;
                continue;
            }
            let start = cursor;
            while cursor < filtered.len()
                && matches!(
                    filtered[cursor].1["kind"].as_str(),
                    Some("tool" | "thought")
                )
            {
                cursor += 1
            }
            let group = &filtered[start..cursor];
            if group.len() == 1 {
                out = out.child(self.render_process_segment(
                    session,
                    index + offset,
                    snapshot,
                    segment,
                    meta,
                    cx,
                ));
                continue;
            }
            let group_tools = group
                .iter()
                .filter_map(|(_, s)| tools.iter().find(|t| t["toolCallId"] == s["toolCallId"]))
                .cloned()
                .collect::<Vec<_>>();
            let live = streaming
                && cursor == filtered.len()
                && (group_tools.iter().any(presentation::running)
                    || group.last().is_some_and(|(_, s)| s["kind"] == "thought"));
            let label = if live {
                group_tools
                    .last()
                    .map(|t| self.tool_activity_label(t))
                    .unwrap_or_else(|| self.translated("chat.thinking"))
            } else {
                let summaries = presentation::summary(&group_tools);
                presentation::capitalize(&if summaries.is_empty() {
                    self.translated("toolSummary.think")
                } else {
                    summaries
                        .iter()
                        .map(|k| self.translated(k))
                        .collect::<Vec<_>>()
                        .join(&self.translated("chat.toolRunJoin"))
                })
            };
            let key = format!("activity-group:{session}:{}", index + offset);
            let open = self.expanded.contains(&key);
            let mut block =
                div()
                    .py(px(2.))
                    .child(self.disclosure(key, "list-checks.svg", label, open, cx));
            if open {
                let mut children = div()
                    .ml_4()
                    .mt_1()
                    .pl_2()
                    .border_l_1()
                    .border_color(crate::theme::alpha(self.theme.border, 0.4))
                    .flex()
                    .flex_col()
                    .gap_1();
                for (offset, segment) in group {
                    children = children.child(self.render_process_segment(
                        session,
                        index + offset,
                        snapshot,
                        segment,
                        meta,
                        cx,
                    ));
                }
                block = block.child(children)
            }
            out = out.child(block);
        }
        out
    }
    fn tool_activity_label(&self, tool: &Value) -> String {
        if tool["kind"] == "think"
            && !tool["title"].as_str().unwrap_or("").trim().is_empty()
            && !presentation::denied(tool)
            && tool["status"] != "cancelled"
        {
            return tool["title"].as_str().unwrap().into();
        }
        let target = presentation::target(tool);
        let target = if presentation::skill(tool).is_some() {
            self.translated("tool.skillSuffix")
                .replace("{name}", &target)
        } else {
            target
        };
        format!("{} {}", self.translated(&presentation::verb(tool)), target)
            .trim()
            .into()
    }
    pub(super) fn render_tool_row(
        &self,
        session: &str,
        index: usize,
        original: &Value,
        streaming: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let mut tool = original.clone();
        if !streaming && presentation::running(&tool) {
            tool["status"] = json!("cancelled")
        }
        let key = format!(
            "tool-body:{session}:{}",
            tool["toolCallId"].as_str().unwrap_or("")
        );
        let open = self.expanded.contains(&key);
        let denied = presentation::denied(&tool);
        let status = if denied {
            "denied"
        } else {
            tool["status"].as_str().unwrap_or("pending")
        };
        let glyph = match presentation::kind(&tool) {
            "read" => "file-text.svg",
            "edit" => "file-pen.svg",
            "search" => "search.svg",
            "execute" => "terminal.svg",
            "fetch" => "globe.svg",
            "think" => "brain.svg",
            "list" => "list-tree.svg",
            _ => "wrench.svg",
        };
        let content = tool["content"].as_array().cloned().unwrap_or_default();
        let body_blocks = content
            .iter()
            .filter(|b| b["content"]["type"] != "image")
            .collect::<Vec<_>>();
        let images = content
            .iter()
            .filter(|b| b["content"]["type"] == "image")
            .collect::<Vec<_>>();
        let has_body = !body_blocks.is_empty()
            || tool["locations"].as_array().is_some_and(|a| !a.is_empty())
            || tool.get("rawInput").is_some()
            || tool.get("rawOutput").is_some() && images.is_empty();
        let mut header = self
            .disclosure(key, glyph, self.tool_activity_label(&tool), open, cx)
            .when(!has_body, |d| d.cursor_default());
        if status != "completed" {
            let label = match status {
                "denied" => self.translated("tool.denied"),
                "in_progress" => "In progress".into(),
                "failed" => "Failed".into(),
                "cancelled" => "Cancelled".into(),
                _ => "Started".into(),
            };
            header = header.child(
                div()
                    .rounded(px(4.))
                    .px(px(6.))
                    .py(px(2.))
                    .text_size(px(10.))
                    .line_height(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if status == "failed" {
                        self.theme.danger
                    } else if denied {
                        self.theme.feedback.warning
                    } else {
                        self.theme.muted
                    })
                    .bg(self.theme.panel)
                    .child(label),
            );
        }
        let mut row = div().py(px(2.)).child(header);
        if open && has_body {
            if let Some(raw) = tool.get("rawInput") {
                row = row.child(div().ml_7().mt_1().child(self.tool_pre(
                    format!("tool-input-{session}-{index}"),
                    safe_json(raw),
                    self.theme.muted,
                )));
            }
            let mut body = div()
                .id(ElementId::Name(
                    format!("tool-results-{session}-{index}").into(),
                ))
                .ml_7()
                .mt_1()
                .max_h(px((self.viewport_height * 0.5).min(480.)))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(6.))
                .text_size(px(12.));
            let mut locations = div().flex().flex_wrap().gap_1();
            for location in tool["locations"].as_array().into_iter().flatten() {
                if let Some(path) = location["path"].as_str() {
                    let line = location["line"]
                        .as_i64()
                        .map(|n| format!(":{n}"))
                        .unwrap_or_default();
                    locations = locations.child(
                        div()
                            .rounded(px(4.))
                            .bg(crate::theme::alpha(self.theme.panel, 0.6))
                            .px(px(6.))
                            .py(px(2.))
                            .font_family("Menlo")
                            .text_size(px(11.))
                            .text_color(self.theme.muted)
                            .child(format!("{}{line}", presentation::short_path(path))),
                    );
                }
            }
            body = body.child(locations);
            for (i, block) in body_blocks.iter().enumerate() {
                body = body.child(self.render_tool_content(
                    &format!("{session}-{index}-{i}"),
                    block,
                    cx,
                ))
            }
            if body_blocks.is_empty() {
                if let Some(raw) = tool.get("rawOutput") {
                    body = body.child(self.render_tool_output(&format!("{session}-{index}"), raw))
                }
            }
            row = row.child(body);
        }
        if !images.is_empty() {
            let mut image_row = div().ml_7().mt(px(6.)).flex().flex_col().gap(px(6.));
            for (i, block) in images.iter().enumerate() {
                image_row = image_row.child(self.render_tool_content(
                    &format!("image-{session}-{index}-{i}"),
                    block,
                    cx,
                ))
            }
            row = row.child(image_row);
        }
        row.child(self.render_mcp_app(&tool, cx)).into_any_element()
    }
    fn tool_pre(&self, id: String, text: String, color: Hsla) -> Stateful<Div> {
        div()
            .id(ElementId::Name(id.into()))
            .overflow_x_scroll()
            .rounded(px(4.))
            .bg(crate::theme::alpha(self.theme.panel, 0.6))
            .p_2()
            .font_family("Menlo")
            .text_size(px(11.))
            .line_height(px(18.))
            .text_color(color)
            .child(text)
    }
    fn render_tool_output(&self, id: &str, raw: &Value) -> Div {
        let mut out = div().flex().flex_col().gap(px(6.));
        if let Some(stdout) = raw["stdout"].as_str() {
            if let Some(code) = raw["exit_code"].as_i64().filter(|c| *c != 0) {
                out = out.child(
                    div()
                        .rounded(px(4.))
                        .px_2()
                        .py_1()
                        .text_color(self.theme.danger)
                        .bg(crate::theme::alpha(self.theme.danger, 0.08))
                        .child(format!("exit {code}")),
                );
            }
            if !stdout.is_empty() {
                out = out.child(self.tool_pre(format!("stdout-{id}"), stdout.into(), self.theme.fg))
            }
            if let Some(stderr) = raw["stderr"].as_str().filter(|s| !s.is_empty()) {
                out = out.child(self.tool_pre(
                    format!("stderr-{id}"),
                    stderr.into(),
                    self.theme.muted,
                ))
            }
        } else {
            out = out.child(self.tool_pre(format!("output-{id}"), safe_json(raw), self.theme.muted))
        }
        out
    }
    fn render_tool_content(&self, id: &str, block: &Value, cx: &Context<Self>) -> Div {
        if block["type"] == "diff" {
            let mut diff = div()
                .rounded(px(4.))
                .border_1()
                .border_color(crate::theme::alpha(self.theme.border, 0.4))
                .overflow_hidden();
            if let Some(path) = block["path"].as_str() {
                diff = diff.child(
                    div()
                        .px_2()
                        .py_1()
                        .font_family("Menlo")
                        .text_size(px(11.))
                        .text_color(self.theme.muted)
                        .border_b_1()
                        .border_color(crate::theme::alpha(self.theme.border, 0.4))
                        .child(path.to_string()),
                );
            }
            let mut lines = div()
                .id(ElementId::Name(format!("diff-{id}").into()))
                .max_h(px(260.))
                .overflow_y_scroll()
                .font_family("Menlo")
                .text_size(px(11.))
                .line_height(px(18.));
            for (field, sign, color) in [
                ("oldText", "−", self.theme.danger),
                ("newText", "+", self.theme.feedback.success),
            ] {
                for line in block[field].as_str().unwrap_or("").split('\n') {
                    lines = lines.child(
                        div()
                            .flex()
                            .bg(crate::theme::alpha(color, 0.04))
                            .text_color(color)
                            .child(
                                div()
                                    .w(px(20.))
                                    .flex_shrink_0()
                                    .px_1()
                                    .text_right()
                                    .opacity(0.6)
                                    .child(sign),
                            )
                            .child(div().flex_1().min_w_0().px_1().child(if line.is_empty() {
                                " ".into()
                            } else {
                                line.trim_end_matches('\r').to_string()
                            })),
                    );
                }
            }
            return diff.child(lines);
        }
        if block["type"] == "terminal" {
            return div()
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(4.))
                .bg(crate::theme::alpha(self.theme.bg, 0.7))
                .px_2()
                .py_1()
                .text_color(self.theme.muted)
                .child(icon("terminal.svg", 12.))
                .child(div().font_family("Menlo").text_size(px(11.)).child(format!(
                    "terminal {}",
                    block["terminalId"].as_str().unwrap_or("")
                )));
        }
        let content = &block["content"];
        if content["type"] == "text" {
            return div().child(self.tool_pre(
                format!("content-{id}"),
                content["text"].as_str().unwrap_or("").into(),
                self.theme.fg,
            ));
        }
        if content["type"] == "image" {
            let url = if let Some(data) = content["data"].as_str() {
                format!(
                    "data:{};base64,{data}",
                    content["mimeType"].as_str().unwrap_or("image/png")
                )
            } else {
                content["uri"].as_str().unwrap_or("").to_string()
            };
            return crate::markdown::render_in(&format!("![]({url})"), self.theme, Some(&self.cwd));
        }
        if let Some(uri) = content["uri"].as_str() {
            let uri = uri.to_string();
            return div().child(
                self.button(format!("tool-uri-{id}"), uri.clone())
                    .child(icon("globe.svg", 12.))
                    .on_click(cx.listener(move |s, _, _, cx| s.open_link(&uri, cx))),
            );
        }
        div()
    }
    pub(super) fn render_plan_document(
        &self,
        session: &str,
        index: usize,
        snapshot: &Value,
        cx: &Context<Self>,
    ) -> Div {
        let mut document = snapshot["planDocument"].clone();
        if document.is_null()
            && self
                .sessions
                .iter()
                .any(|s| s.id == session && s.agent_id == "claude-acp")
        {
            if let Some(tool) = snapshot["tools"]
                .as_array()
                .into_iter()
                .flatten()
                .rfind(|t| t["toolName"] == "ExitPlanMode" && t["rawInput"]["plan"].is_string())
            {
                let text = tool["rawInput"]["plan"].as_str().unwrap();
                let title = text
                    .lines()
                    .find_map(|l| l.strip_prefix("# "))
                    .unwrap_or("Plan");
                document = json!({"id":tool["toolCallId"],"title":title,"markdown":text});
            }
        }
        if !document.is_object() {
            return div();
        }
        let key = format!("plan-document:{session}:{index}");
        let open = self.expanded.contains(&key);
        let title = document["title"]
            .as_str()
            .unwrap_or(if document["uri"].is_string() {
                "Plan file"
            } else {
                "Markdown document"
            });
        let markdown = document["markdown"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| {
                format!(
                    "[Open plan file]({})",
                    document["uri"].as_str().unwrap_or("")
                )
            });
        div()
            .py(px(2.))
            .child(self.disclosure(key, "lightbulb.svg", format!("Plan  {title}"), open, cx))
            .when(open, |d| {
                d.child(div().ml_5().mt_2().child(crate::markdown::render_in(
                    &markdown,
                    self.theme,
                    Some(&self.cwd),
                )))
            })
    }
}
fn safe_json(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| serde_json::to_string_pretty(value).unwrap_or_default())
}
