//! Composer @ references and file transfer, using source composer-mentions.ts rules.
use super::*;
use std::sync::mpsc;
#[derive(Clone, Debug)]
pub(super) struct MentionMatch {
    pub start: usize,
    pub end: usize,
    pub query: String,
}
#[derive(Clone)]
pub(super) enum Candidate {
    Session {
        id: String,
        title: String,
        agent: String,
    },
    File(Value),
    Browse,
}
pub(super) struct Mentions {
    pub references: HashMap<String, Vec<Value>>,
    pub files: Vec<Value>,
    pub dismissed: Option<String>,
    pub query_key: String,
    pub index: usize,
    generation: u64,
    tx: mpsc::Sender<(u64, Vec<Value>)>,
    rx: mpsc::Receiver<(u64, Vec<Value>)>,
}
impl Mentions {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            references: HashMap::new(),
            files: vec![],
            dismissed: None,
            query_key: String::new(),
            index: 0,
            generation: 0,
            tx,
            rx,
        }
    }
}
pub(super) fn resolve(text: &str, caret: usize) -> Option<MentionMatch> {
    if !text.is_char_boundary(caret) {
        return None;
    }
    if text[caret..]
        .chars()
        .next()
        .is_some_and(|c| !c.is_whitespace())
    {
        return None;
    }
    let token_start = text[..caret]
        .rfind(char::is_whitespace)
        .map(|n| n + text[n..].chars().next().unwrap().len_utf8())
        .unwrap_or(0);
    let token = &text[token_start..caret];
    let query = token.strip_prefix('@')?;
    Some(MentionMatch {
        start: token_start,
        end: caret,
        query: query.into(),
    })
}
pub(super) fn consume(text: &str, m: &MentionMatch) -> (String, usize) {
    let suffix = m.end
        + text[m.end..]
            .chars()
            .next()
            .filter(|c| c.is_whitespace())
            .map(char::len_utf8)
            .unwrap_or(0);
    (format!("{}{}", &text[..m.start], &text[suffix..]), m.start)
}
pub(super) fn prompt_context(text: &str, references: &[Value]) -> String {
    let references = references
        .iter()
        .filter(|v| {
            v["session_id"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty())
                && v["title"].as_str().is_some_and(|s| !s.trim().is_empty())
        })
        .collect::<Vec<_>>();
    if references.is_empty() {
        return text.into();
    }
    let context = format!(
        "# Referenced sessions:\nThe user mentioned the following other Backchat sessions. Use the `openma_sessions_read` tool for the session IDs below when you need their conversation content; do not guess or rely on the titles alone.\n<session-references>\n{}\n</session-references>",
        serde_json::to_string(&references).unwrap()
    );
    if text.trim().is_empty() {
        context
    } else {
        format!("{context}\n\n{text}")
    }
}
impl Backchat {
    pub(super) fn mention_match(&self, cx: &App) -> Option<MentionMatch> {
        if self.is_openma() {
            return None;
        }
        let input = self.input.read(cx);
        let text = input.text();
        if self.mentions.dismissed.as_deref() == Some(&text) {
            return None;
        }
        resolve(&text, input.cursor())
    }
    pub(super) fn mention_candidates(&self, cx: &App) -> Vec<Candidate> {
        let Some(m) = self.mention_match(cx) else {
            return vec![];
        };
        let query = m.query.trim().to_lowercase();
        let mut candidates = self
            .sessions
            .iter()
            .filter(|s| {
                s.id != self.active
                    && [&s.title, &s.id, &s.agent_id]
                        .iter()
                        .any(|v| v.to_lowercase().contains(&query))
            })
            .map(|s| Candidate::Session {
                id: s.id.clone(),
                title: if s.title.is_empty() {
                    s.id.clone()
                } else {
                    s.title.clone()
                },
                agent: s.agent_id.clone(),
            })
            .collect::<Vec<_>>();
        candidates.extend(
            self.mentions
                .files
                .iter()
                .filter(|f| {
                    ["name", "path"]
                        .iter()
                        .any(|k| f[*k].as_str().unwrap_or("").to_lowercase().contains(&query))
                })
                .cloned()
                .map(Candidate::File),
        );
        candidates.truncate(7);
        candidates.push(Candidate::Browse);
        candidates
    }
    pub(super) fn poll_mentions(&mut self, cx: &mut Context<Self>) {
        let key = self
            .mention_match(cx)
            .map(|m| format!("{}:{}:{}:{}", self.cwd.display(), m.start, m.end, m.query))
            .unwrap_or_default();
        if key != self.mentions.query_key {
            self.mentions.query_key = key;
            self.mentions.generation += 1;
            self.mentions.files.clear();
            self.mentions.index = 0;
            if let Some(m) = self.mention_match(cx) {
                let root = self.cwd.clone();
                let generation = self.mentions.generation;
                let tx = self.mentions.tx.clone();
                std::thread::spawn(move || {
                    let files = backchat_core::local_files::search_files(&root, &m.query, 8)
                        .unwrap_or_default();
                    let _ = tx.send((generation, files));
                });
            }
            self.update_composer_keys(cx);
            cx.notify();
        }
        let mut changed = false;
        while let Ok((generation, files)) = self.mentions.rx.try_recv() {
            if generation == self.mentions.generation {
                self.mentions.files = files;
                changed = true
            }
        }
        if changed {
            self.update_composer_keys(cx);
            cx.notify();
        }
    }
    pub(super) fn pick_mention(
        &mut self,
        candidate: Candidate,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(m) = self.mention_match(cx) else {
            return;
        };
        let (text, caret) = consume(&self.input.read(cx).text(), &m);
        self.input.update(cx, |i, cx| {
            i.set_text(text, cx);
            i.select_bytes(caret..caret, cx)
        });
        match candidate {
            Candidate::Session { id, title, .. } => {
                let refs = self
                    .mentions
                    .references
                    .entry(self.active.clone())
                    .or_default();
                if !refs.iter().any(|r| r["session_id"] == id) {
                    refs.push(json!({"session_id":id,"title":title}));
                }
            }
            Candidate::File(f) => {
                if let Some(path) = f["path"].as_str() {
                    self.merge_attachments(vec![PathBuf::from(path)], cx)
                }
            }
            Candidate::Browse => self.attach(cx),
        }
        self.mentions.dismissed = None;
        self.update_composer_keys(cx);
        w.focus(&self.input.read(cx).focus);
        cx.notify();
    }
    pub(super) fn render_mentions(&self, cx: &Context<Self>) -> Div {
        let info = self.theme.feedback.info;
        let mut list = div()
            .id("mention-picker")
            .mb_2()
            .rounded(px(16.))
            .border_1()
            .border_color(self.theme.surface.raised_border)
            .bg(self.theme.panel)
            .p(px(6.))
            .max_h(px(360_f32.min(self.viewport_height - 220.)))
            .overflow_y_scroll()
            .child(
                div()
                    .h(px(24.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .letter_spacing(px(0.8))
                    .text_color(self.theme.subtle)
                    .child(icon("at-sign.svg", 12.))
                    .child(self.translated("chat.mentionSessions").to_uppercase()),
            );
        for (index, candidate) in self.mention_candidates(cx).into_iter().enumerate() {
            let (title, subtitle, glyph) = match &candidate {
                Candidate::Session { id, title, agent } => (
                    title.clone(),
                    format!("{agent} · {}", id.chars().take(12).collect::<String>()),
                    "at-sign.svg",
                ),
                Candidate::File(f) => (
                    f["name"].as_str().unwrap_or("").into(),
                    f["path"].as_str().unwrap_or("").into(),
                    "file-text.svg",
                ),
                Candidate::Browse => (
                    self.tr("Choose a file…", "选择文件…").into(),
                    "Select from any folder".into(),
                    "folder-open.svg",
                ),
            };
            let selected = self.mentions.index == index;
            let hover = self.theme.control.hover;
            list = list.child(
                div()
                    .id(ElementId::Name(format!("mention-row-{index}").into()))
                    .group("mention-row")
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(7.))
                    .rounded(px(9.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(hover))
                    .hover(move |d| d.bg(hover))
                    .on_mouse_move(cx.listener(move |s, _, _, cx| {
                        if s.mentions.index != index {
                            s.mentions.index = index;
                            cx.notify()
                        }
                    }))
                    .child(
                        div()
                            .size(px(28.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(crate::theme::mix(info, self.theme.border, 0.3, false))
                            .bg(crate::theme::mix(info, self.theme.bg, 0.08, false))
                            .child(icon(glyph, 14.).text_color(info)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .line_height(px(20.))
                                    .truncate()
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .text_color(self.theme.subtle)
                                    .truncate()
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        div()
                            .w(px(18.))
                            .flex_shrink_0()
                            .child(icon("corner-down-left.svg", 14.).text_color(self.theme.subtle))
                            .when(!selected, |d| {
                                d.opacity(0.).group_hover("mention-row", |d| d.opacity(1.))
                            }),
                    )
                    .on_click(
                        cx.listener(move |s, _, w, cx| s.pick_mention(candidate.clone(), w, cx)),
                    ),
            );
        }
        div().child(list)
    }
    pub(super) fn render_references(&self, cx: &Context<Self>) -> Div {
        let mut out = div().flex().flex_col().gap_1();
        for (index, reference) in self
            .mentions
            .references
            .get(&self.active)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let id = reference["session_id"].as_str().unwrap_or("").to_string();
            out = out.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(self.theme.border)
                    .px_2()
                    .py_1()
                    .text_size(px(12.))
                    .child(icon("chat.svg", 14.).text_color(self.theme.subtle))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .child(reference["title"].as_str().unwrap_or("").to_string()),
                    )
                    .child(
                        self.button(format!("remove-reference-{index}"), "×")
                            .on_click(cx.listener(move |s, _, w, cx| {
                                if let Some(refs) = s.mentions.references.get_mut(&s.active) {
                                    refs.retain(|r| r["session_id"] != id)
                                }
                                w.focus(&s.input.read(cx).focus);
                                cx.notify()
                            })),
                    ),
            );
        }
        out
    }
    pub(super) fn merge_attachments(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        for path in paths {
            if !path.is_file() {
                continue;
            }
            if !self.attachments.contains(&path) {
                self.attachments.push(path)
            }
        }
        self.attachments.truncate(10);
        cx.notify();
    }
    pub(super) fn paste_composer_image(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let side = self.focused_side_composer(w, cx);
        if self.page != Page::Chat
            || !(side.is_some()
                || self.input.read(cx).focus.is_focused(w)
                || self.focus.is_focused(w))
            || self.is_openma()
        {
            return;
        }
        let Some(clipboard) = cx.read_from_clipboard() else {
            return;
        };
        let mut paths = vec![];
        for entry in clipboard.into_entries() {
            if let ClipboardEntry::Image(image) = entry {
                let ext = match image.format() {
                    ImageFormat::Png => "png",
                    ImageFormat::Jpeg => "jpg",
                    ImageFormat::Gif => "gif",
                    ImageFormat::Webp => "webp",
                    ImageFormat::Svg => "svg",
                    _ => {
                        self.notice = Some(
                            "Could not attach clipboard image: unsupported image format.".into(),
                        );
                        continue;
                    }
                };
                let folder = self.root.join("captures");
                let path = folder.join(format!("{}-pasted-image.{}", Uuid::new_v4(), ext));
                match std::fs::create_dir_all(&folder)
                    .and_then(|_| std::fs::write(&path, image.bytes()))
                {
                    Ok(()) => paths.push(path),
                    Err(e) => self.notice = Some(format!("Could not save clipboard image: {e}")),
                }
            }
        }
        if let Some(id) = side {
            self.merge_side_attachments(&id, paths, cx)
        } else {
            self.merge_attachments(paths, cx);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn original_mention_examples_and_unicode_carets() {
        let m = resolve("Compare @des", 12).unwrap();
        assert_eq!((m.start, m.end, m.query.as_str()), (8, 12, "des"));
        assert!(resolve("email me@design", 15).is_none());
        assert!(resolve("@design then", 3).is_none());
        let m = resolve("@des later", 4).unwrap();
        assert_eq!(consume("@des later", &m), ("later".into(), 0));
        let text = "讨论 @项目";
        let m = resolve(text, text.len()).unwrap();
        assert_eq!(m.query, "项目");
        assert_eq!(consume(text, &m), ("讨论 ".into(), 7));
    }
    #[::core::prelude::v1::test]
    fn references_keep_exact_tool_context() {
        let refs = vec![json!({"session_id":"a","title":"Design"})];
        let p = prompt_context("Compare", &refs);
        assert!(p.contains("openma_sessions_read"));
        assert!(p.ends_with("\n\nCompare"));
        assert_eq!(prompt_context(" x ", &[]), " x ");
    }
}
#[cfg(test)]
mod original_oracle {
    use super::*;
    #[::core::prelude::v1::test]
    fn matches_211_executed_original_typescript_cases() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../assets/composer-ui-oracle.json")).unwrap();
        assert_eq!(cases.len(), 211);
        for case in cases {
            match case["kind"].as_str().unwrap() {
                "config" => {
                    let input = case["input"].as_array().unwrap();
                    assert_eq!(
                        crate::composer_logic::permission_option(input)
                            .cloned()
                            .unwrap_or(Value::Null),
                        case["permission"]
                    );
                    assert_eq!(
                        json!(crate::composer_logic::inline_options(input)),
                        case["inline"]
                    );
                    assert_eq!(
                        json!(crate::composer_logic::run_options(input)),
                        case["run"]
                    );
                }
                "mention" => {
                    let text = case["text"].as_str().unwrap();
                    let utf16 = case["caret"].as_u64().unwrap() as usize;
                    let mut count = 0;
                    let mut caret = 0;
                    for ch in text.chars() {
                        if count >= utf16 {
                            break;
                        }
                        count += ch.len_utf16();
                        caret += ch.len_utf8();
                    }
                    let m = resolve(text, caret);
                    let actual=m.as_ref().map(|m|json!({"query":m.query,"start":text[..m.start].encode_utf16().count(),"end":text[..m.end].encode_utf16().count()})).unwrap_or(Value::Null);
                    assert_eq!(actual, case["match"], "{case}");
                    let (next, offset) = m
                        .as_ref()
                        .map(|m| consume(text, m))
                        .unwrap_or((text.into(), caret));
                    assert_eq!(
                        json!({"text":next,"caret":next[..offset].encode_utf16().count()}),
                        case["consumed"],
                        "{case}"
                    );
                }
                "context" => assert_eq!(
                    prompt_context(
                        case["text"].as_str().unwrap(),
                        case["references"].as_array().unwrap()
                    ),
                    case["expected"].as_str().unwrap()
                ),
                _ => unreachable!(),
            }
        }
    }
}
