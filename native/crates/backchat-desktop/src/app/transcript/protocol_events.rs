//! Original RawEventInspector and presentation-only internal activity filtering.
use super::*;
use std::borrow::Cow;
// HTML dd uses normal white-space; only the payload pre preserves newlines.
fn metadata_text(value: &str) -> String {
    value
        .split(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{000c}'))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn activity_snapshot<'a>(source: &'a Value, agent_id: &str) -> (Cow<'a, Value>, bool) {
    let document = backchat_core::protocol_inspector::plan_document(source, agent_id);
    let has_plan = document.is_some();
    let hidden = source["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|tool| {
            document
                .as_ref()
                .and_then(|d| d.get("sourceToolCallId"))
                .is_some_and(|id| *id == tool["toolCallId"])
                || backchat_core::protocol_inspector::internal_tool_activity(agent_id, tool)
        })
        .filter_map(|t| t["toolCallId"].as_str())
        .collect::<HashSet<_>>();
    if hidden.is_empty() && document.as_ref() == source.get("planDocument") {
        return (Cow::Borrowed(source), has_plan);
    }
    if hidden.is_empty() && document.is_none() && source.get("planDocument").is_none() {
        return (Cow::Borrowed(source), false);
    }
    let mut out = source.clone();
    if let Some(object) = out.as_object_mut() {
        if let Some(document) = document {
            object.insert("planDocument".into(), document);
        } else {
            object.remove("planDocument");
        }
    }
    if !hidden.is_empty() {
        if let Some(tools) = out["tools"].as_array_mut() {
            tools.retain(|t| {
                !t["toolCallId"]
                    .as_str()
                    .is_some_and(|id| hidden.contains(id))
            });
        }
        if let Some(timeline) = out["timeline"].as_array_mut() {
            timeline.retain(|t| {
                t["kind"] != "tool"
                    || !t["toolCallId"]
                        .as_str()
                        .is_some_and(|id| hidden.contains(id))
            });
        }
    }
    (Cow::Owned(out), has_plan)
}
impl Backchat {
    pub(super) fn render_protocol_events(
        &self,
        session: &str,
        turn: &str,
        events: &[Value],
        cx: &Context<Self>,
    ) -> Div {
        let t = self.theme;
        let l = self.layout();
        let pane_width = self
            .transcript_scroll(session)
            .map(|scroll| f32::from(scroll.bounds().size.width))
            .filter(|width| *width > 0.)
            .unwrap_or(l.transcript.width);
        let content_width = (pane_width.min(l.transcript.width) - 2. * l.transcript.inset).max(1.);
        // Explicit constraints keep intrinsic long tokens from expanding the
        // nested Taffy block. These are the source border/padding deductions.
        let event_width = (content_width - 2. * (l.px(12.) + 1.)).max(1.);
        let payload_width = (event_width - 2. * l.px(8.)).max(1.);
        let mut out = div()
            .w_full()
            .min_w_0()
            .max_w(px(content_width))
            .flex()
            .flex_col()
            .gap(px(l.px(8.)))
            .rounded(px(l.px(12.)))
            .border_1()
            .border_color(crate::theme::alpha(t.border, 0.45))
            .bg(crate::theme::alpha(t.panel, 0.25))
            .p(px(l.px(12.)))
            .child(crate::accessibility::marker(
                format!("raw-protocol-{session}-{turn}"),
                accesskit::Role::Region,
                self.translated("chat.rawProtocolEvents"),
                None,
                false,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(l.px(8.)))
                    .text_size(px(l.px(12.)))
                    .line_height(px(l.px(16.)))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.muted)
                    .child(icon("braces.svg", l.px(14.)))
                    .child("Protocol events"),
            );
        for (i, event) in events.iter().enumerate() {
            let mut metadata = div().flex().flex_col().gap(px(l.px(4.)));
            for (label, value) in [
                ("Method", event["method"].as_str().unwrap_or("").to_owned()),
                ("Type", event["type"].as_str().unwrap_or("").to_owned()),
                ("Status", event["status"].as_str().unwrap_or("").to_owned()),
                (
                    "Error",
                    event
                        .get("error")
                        .map(|v| serde_json::to_string_pretty(v).unwrap_or_default())
                        .unwrap_or("None".into()),
                ),
            ] {
                metadata = metadata.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(l.px(8.)))
                        .child(
                            div()
                                .w(px(l.px(40.265625)))
                                .flex_shrink_0()
                                .text_color(t.subtle)
                                .child(label),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family("Menlo")
                                .text_color(t.fg)
                                .child(metadata_text(&value)),
                        ),
                );
            }
            let payload =
                serde_json::to_string_pretty(event.get("payload").unwrap_or(&Value::Null))
                    .unwrap_or_else(|_| "null".into());
            let scope = self.response_scope(session, turn, format!("protocol-{i}-payload"), cx);
            let mut style = TextStyle::default();
            style.font_family = "Menlo".into();
            style.color = t.muted;
            style.font_weight = FontWeight::NORMAL;
            let runs = vec![style.to_run(payload.len())];
            let scroll = self
                .transcript_ui
                .protocol_scrolls
                .borrow_mut()
                .entry(format!("protocol-payload-{session}-{turn}-{i}"))
                .or_default()
                .clone();
            out = out.child(
                div()
                    .w_full()
                    .min_w_0()
                    .max_w(px(event_width))
                    .flex()
                    .flex_col()
                    .gap(px(l.px(8.)))
                    .rounded(px(l.px(8.)))
                    .bg(crate::theme::alpha(t.bg, 0.55))
                    .p(px(l.px(8.)))
                    .text_size(px(l.px(11.)))
                    .line_height(px(l.px(24.)))
                    .child(metadata)
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .max_w(px(payload_width))
                            .child(div().mb(px(l.px(4.))).text_color(t.subtle).child("Payload"))
                            .child(
                                div()
                                    .id(ElementId::Name(
                                        format!("protocol-payload-{session}-{turn}-{i}").into(),
                                    ))
                                    .max_h(px(l.px(256.)))
                                    .overflow_scroll()
                                    .scroll_descendant_overflow()
                                    .track_scroll(&scroll)
                                    .w(px(payload_width))
                                    .max_w(px(payload_width))
                                    .min_w_0()
                                    .rounded(px(l.px(4.)))
                                    .bg(crate::theme::alpha(t.panel, 0.55))
                                    .p(px(l.px(8.)))
                                    .font_family("Menlo")
                                    .text_color(t.muted)
                                    .child(crate::selection::text_semantic_word_wrap(
                                        &scope,
                                        "payload",
                                        payload,
                                        runs,
                                        t.muted,
                                        vec![],
                                        crate::selection::TextSemantics::Code,
                                    )),
                            ),
                    ),
            );
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn metadata_collapses_html_whitespace_but_not_unicode_content() {
        assert_eq!(
            metadata_text("{\n  \"code\": \"FIXTURE\",\n  \"message\": \"原始协议 🦀\"\n}"),
            "{ \"code\": \"FIXTURE\", \"message\": \"原始协议 🦀\" }"
        );
        assert_eq!(metadata_text("a\u{00a0}b"), "a\u{00a0}b");
    }
    #[::core::prelude::v1::test]
    fn hides_review_before_settling_without_mutating_persisted_projection() {
        let source = json!({"timeline":[{"kind":"tool","toolCallId":"review"},{"kind":"tool","toolCallId":"real"}],"tools":[{"toolCallId":"review","status":"in_progress","rawInput":{"reviewId":"r","threadId":"t","turnId":"u","review":{"status":"approved"},"action":{}}},{"toolCallId":"real","title":"Guardian Review","status":"completed"}]});
        let (visible, _) = activity_snapshot(&source, "codex-acp");
        assert_eq!(visible["tools"].as_array().unwrap().len(), 1);
        assert_eq!(source["tools"].as_array().unwrap().len(), 2);
        assert_eq!(visible["timeline"][0]["toolCallId"], "real");
        let (other, _) = activity_snapshot(&source, "claude-acp");
        assert_eq!(*other, source);
    }
}
