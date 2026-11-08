//! GFM text is parsed and laid out natively. No HTML document or webview is involved.
mod html;
mod remend;
mod streaming;
use crate::theme::Theme;
use gpui::prelude::*;
use gpui::*;
use pulldown_cmark::{CodeBlockKind, Event, Tag, TagEnd};
use std::{ops::Range, path::Path, sync::Arc};
/// The original settled thought branch omits the assistant block-rhythm class.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum MarkdownStyle {
    #[default]
    Assistant,
    Thought,
}
impl MarkdownStyle {
    fn body(self) -> f32 {
        if self == Self::Thought { 13. } else { 14. }
    }
    fn leading(self) -> f32 {
        if self == Self::Thought { 24. } else { 21. }
    }
    fn tracking(self) -> f32 {
        if self == Self::Thought { 0. } else { -0.28 }
    }
    fn color(self, theme: Theme) -> Hsla {
        if self == Self::Thought {
            theme.muted
        } else {
            theme.fg
        }
    }
}
#[derive(Default, Clone)]
struct Inline {
    text: String,
    runs: Vec<TextRun>,
    links: Vec<(Range<usize>, String, usize)>,
    live: bool,
    style: MarkdownStyle,
}
#[derive(Default, Clone)]
struct Marks {
    baseline: f32,
    monospace: u8,
    strong: u8,
    emphasis: u8,
    strike: u8,
    link: Option<String>,
    link_id: usize,
    live: bool,
}
#[derive(Clone)]
enum Block {
    Text {
        inline: Inline,
        heading: u8,
        quote: usize,
        depth: usize,
        prefix: String,
    },
    Code {
        language: String,
        text: String,
        depth: usize,
        quote: usize,
    },
    Rule,
    Image {
        url: String,
        alt: String,
        title: String,
    },
    Table(Vec<Vec<Inline>>, Vec<pulldown_cmark::Alignment>),
    Details {
        summary: String,
        blocks: Vec<Block>,
        open: bool,
    },
}
fn append(inline: &mut Inline, text: &str, marks: &Marks, code: bool, theme: Theme) {
    if text.is_empty() {
        return;
    }
    inline.live = marks.live;
    let start = inline.text.len();
    inline.text.push_str(text);
    let mut font = font(if code || marks.monospace > 0 {
        "Menlo"
    } else {
        ".AppleSystemUIFont"
    });
    font.weight = if code || marks.monospace > 0 {
        FontWeight::NORMAL
    } else if marks.strong > 0 {
        FontWeight::SEMIBOLD
    } else {
        FontWeight(430.)
    };
    if marks.emphasis > 0 {
        font.style = FontStyle::Italic
    }
    inline.runs.push(TextRun {
        inline_box: (code || marks.baseline != 0.).then_some(InlineTextBox {
            baseline_offset: px(marks.baseline),
            padding_left: px(if code { 3.25 } else { 0. }),
            padding_right: px(if code { 3.25 } else { 0. }),
            background_height: px(17.0625),
            corner_radius: px(3.),
        }),
        font_size: code.then_some(px(13.)),
        letter_spacing: px(-0.28),
        len: text.len(),
        font,
        color: theme.fg,
        background_color: code.then_some(theme.fg.opacity(0.05)),
        underline: marks.link.as_ref().map(|_| UnderlineStyle {
            thickness: px(1.),
            color: Some(theme.fg),
            wavy: false,
        }),
        strikethrough: (marks.strike > 0).then_some(StrikethroughStyle {
            thickness: px(1.),
            color: Some(theme.muted),
        }),
    });
    if let Some(link) = &marks.link {
        inline
            .links
            .push((start..inline.text.len(), link.clone(), marks.link_id));
    }
}
fn parse(source: &str, theme: Theme) -> Vec<Block> {
    parse_with_breaks(source, theme, false)
}
fn parse_with_breaks(source: &str, theme: Theme, preserve_newlines: bool) -> Vec<Block> {
    parse_events(
        html::events(&remend::complete(source)),
        theme,
        preserve_newlines,
        false,
    )
}
fn parse_events(
    events: Vec<html::HtmlEvent>,
    theme: Theme,
    preserve_newlines: bool,
    live: bool,
) -> Vec<Block> {
    let mut blocks = vec![];
    let mut inline = Inline::default();
    let mut marks = Marks {
        live,
        ..Marks::default()
    };
    let (mut heading, mut quote) = (0u8, 0usize);
    let mut lists: Vec<Option<u64>> = vec![];
    let mut prefix = String::new();
    let mut code: Option<(String, String)> = None;
    let mut image: Option<(String, String, String)> = None;
    let mut table: Option<Vec<Vec<Inline>>> = None;
    let mut cells = vec![];
    let mut alignments = vec![];
    let flush = |blocks: &mut Vec<Block>,
                 inline: &mut Inline,
                 heading: u8,
                 quote: usize,
                 depth: usize,
                 prefix: &mut String| {
        if !inline.text.is_empty() {
            blocks.push(Block::Text {
                inline: std::mem::take(inline),
                heading,
                quote,
                depth,
                prefix: std::mem::take(prefix),
            });
        }
    };
    for event in events {
        let event = match event {
            html::HtmlEvent::BlockedImage(text) => {
                append(&mut inline, &text, &marks, false, theme);
                if let Some(run) = inline.runs.last_mut() {
                    run.inline_box = Some(InlineTextBox {
                        baseline_offset: px(0.),
                        padding_left: px(12.),
                        padding_right: px(12.),
                        background_height: px(28.),
                        corner_radius: px(4.),
                    });
                }
                continue;
            }
            html::HtmlEvent::Baseline(offset) => {
                marks.baseline += offset;
                continue;
            }
            html::HtmlEvent::Monospace(start) => {
                marks.monospace = if start {
                    marks.monospace + 1
                } else {
                    marks.monospace.saturating_sub(1)
                };
                continue;
            }
            html::HtmlEvent::Token(event) => event,
            html::HtmlEvent::Details {
                summary,
                events,
                open,
            } => {
                flush(
                    &mut blocks,
                    &mut inline,
                    heading,
                    quote,
                    lists.len(),
                    &mut prefix,
                );
                blocks.push(Block::Details {
                    summary,
                    blocks: parse_events(events, theme, preserve_newlines, live),
                    open,
                });
                continue;
            }
        };
        match event {
            Event::Start(Tag::Paragraph) => {
                flush(
                    &mut blocks,
                    &mut inline,
                    heading,
                    quote,
                    lists.len(),
                    &mut prefix,
                );
            }
            Event::Start(Tag::Heading { level, .. }) => {
                flush(
                    &mut blocks,
                    &mut inline,
                    heading,
                    quote,
                    lists.len(),
                    &mut prefix,
                );
                heading = level as u8;
            }
            Event::End(TagEnd::Heading(_)) => {
                flush(
                    &mut blocks,
                    &mut inline,
                    heading,
                    quote,
                    lists.len(),
                    &mut prefix,
                );
                heading = 0;
            }
            Event::Start(Tag::Strong) => marks.strong += 1,
            Event::End(TagEnd::Strong) => marks.strong = marks.strong.saturating_sub(1),
            Event::Start(Tag::Emphasis) => marks.emphasis += 1,
            Event::End(TagEnd::Emphasis) => marks.emphasis = marks.emphasis.saturating_sub(1),
            Event::Start(Tag::Strikethrough) => marks.strike += 1,
            Event::End(TagEnd::Strikethrough) => marks.strike = marks.strike.saturating_sub(1),
            Event::Start(Tag::Link { dest_url, .. }) => {
                marks.link_id += 1;
                marks.link = Some(dest_url.to_string());
            }
            Event::End(TagEnd::Link) => marks.link = None,
            Event::Start(Tag::Image {
                dest_url, title, ..
            }) => {
                flush(
                    &mut blocks,
                    &mut inline,
                    heading,
                    quote,
                    lists.len(),
                    &mut prefix,
                );
                image = Some((dest_url.to_string(), String::new(), title.to_string()));
            }
            Event::End(TagEnd::Image) => {
                if let Some((url, alt, title)) = image.take() {
                    blocks.push(Block::Image { url, alt, title })
                }
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                flush(
                    &mut blocks,
                    &mut inline,
                    heading,
                    quote,
                    lists.len(),
                    &mut prefix,
                );
                code = Some((
                    match kind {
                        CodeBlockKind::Fenced(s) => s.to_string(),
                        _ => String::new(),
                    },
                    String::new(),
                ));
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some((language, text)) = code.take() {
                    blocks.push(Block::Code {
                        language,
                        text,
                        depth: lists.len(),
                        quote,
                    });
                }
            }
            Event::Start(Tag::BlockQuote(_)) => quote += 1,
            Event::End(TagEnd::BlockQuote(_)) => {
                flush(
                    &mut blocks,
                    &mut inline,
                    heading,
                    quote,
                    lists.len(),
                    &mut prefix,
                );
                quote = quote.saturating_sub(1);
            }
            Event::Start(Tag::List(start)) => {
                flush(
                    &mut blocks,
                    &mut inline,
                    heading,
                    quote,
                    lists.len(),
                    &mut prefix,
                );
                lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                flush(
                    &mut blocks,
                    &mut inline,
                    heading,
                    quote,
                    lists.len(),
                    &mut prefix,
                );
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                flush(
                    &mut blocks,
                    &mut inline,
                    heading,
                    quote,
                    lists.len(),
                    &mut prefix,
                );
                prefix = if let Some(Some(n)) = lists.last_mut() {
                    let value = format!("{n}.");
                    *n += 1;
                    value
                } else {
                    "•".into()
                };
            }
            Event::End(TagEnd::Item) => flush(
                &mut blocks,
                &mut inline,
                heading,
                quote,
                lists.len(),
                &mut prefix,
            ),
            Event::TaskListMarker(done) => prefix = if done { "☑" } else { "☐" }.into(),
            Event::Start(Tag::Table(alignment)) => {
                alignments = alignment;
                flush(
                    &mut blocks,
                    &mut inline,
                    heading,
                    quote,
                    lists.len(),
                    &mut prefix,
                );
                table = Some(vec![])
            }
            Event::Start(Tag::TableHead) | Event::Start(Tag::TableRow) => cells.clear(),
            Event::End(TagEnd::TableCell) => cells.push(std::mem::take(&mut inline)),
            Event::End(TagEnd::TableHead) | Event::End(TagEnd::TableRow) => {
                if let Some(table) = &mut table {
                    table.push(std::mem::take(&mut cells));
                }
            }
            Event::End(TagEnd::Table) => {
                if let Some(table) = table.take() {
                    blocks.push(Block::Table(table, std::mem::take(&mut alignments)));
                }
            }
            Event::Text(text) => {
                if let Some((_, content)) = &mut code {
                    content.push_str(&text)
                } else if let Some((_, alt, _)) = &mut image {
                    alt.push_str(&text)
                } else {
                    let text = if inline.text.is_empty() || inline.text.ends_with('\n') {
                        text.trim_start_matches([' ', '\t', '\r'])
                    } else {
                        &text
                    };
                    append(&mut inline, text, &marks, false, theme)
                }
            }
            Event::Code(text) => append(&mut inline, &text, &marks, true, theme),
            Event::SoftBreak => {
                if preserve_newlines || !inline.text.ends_with('\n') {
                    append(
                        &mut inline,
                        if preserve_newlines { "\n" } else { " " },
                        &marks,
                        false,
                        theme,
                    )
                }
            }
            Event::HardBreak => append(&mut inline, "\n", &marks, false, theme),
            Event::End(TagEnd::Paragraph) => {
                if table.is_none() {
                    flush(
                        &mut blocks,
                        &mut inline,
                        heading,
                        quote,
                        lists.len(),
                        &mut prefix,
                    )
                }
            }
            Event::Rule => {
                flush(
                    &mut blocks,
                    &mut inline,
                    heading,
                    quote,
                    lists.len(),
                    &mut prefix,
                );
                blocks.push(Block::Rule)
            }
            Event::FootnoteReference(label) => {
                append(&mut inline, &format!("[{label}]"), &marks, false, theme)
            }
            Event::Html(text) | Event::InlineHtml(text) => {
                if !text.starts_with("<!--") {
                    append(&mut inline, &text, &marks, false, theme)
                }
            }
            _ => {}
        }
    }
    flush(
        &mut blocks,
        &mut inline,
        heading,
        quote,
        lists.len(),
        &mut prefix,
    );
    blocks
}
fn inline_element(
    inline: Inline,
    id: String,
    scope: Option<&crate::selection::Scope>,
    theme: Theme,
    cwd: Option<&Path>,
    semantics: crate::selection::TextSemantics,
) -> AnyElement {
    NativeInline {
        inline,
        id,
        scope: scope.cloned(),
        theme,
        cwd: cwd.map(Path::to_path_buf),
        semantics,
    }
    .into_any_element()
}
#[derive(Default)]
struct LinkAppearance {
    failed: std::collections::HashSet<usize>,
}
#[derive(IntoElement)]
struct NativeInline {
    inline: Inline,
    id: String,
    scope: Option<crate::selection::Scope>,
    theme: Theme,
    cwd: Option<std::path::PathBuf>,
    semantics: crate::selection::TextSemantics,
}
fn favicon_url(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    if url.scheme() != "https" {
        return None;
    }
    Some(format!(
        "{}/favicon.ico",
        url.origin().ascii_serialization()
    ))
}
fn anchors(inline: &Inline) -> Vec<(Range<usize>, String, usize)> {
    let mut anchors: Vec<(Range<usize>, String, usize)> = vec![];
    for (range, url, id) in &inline.links {
        if let Some(last) = anchors.last_mut().filter(|(_, _, old)| old == id) {
            last.0.end = range.end;
        } else {
            anchors.push((range.clone(), url.clone(), *id));
        }
    }
    anchors
}
/// CSS line boxes retain the parent strut when an explicit font/size (inline
/// code) introduces a different baseline. Blink rounds each font's ascent and
/// descent before placing that strut; native glyph metrics remain unrounded.
fn inline_line_height(runs:&[TextRun],w:&Window)->Pixels {
    let parent=w.text_style();let size=parent.font_size.to_pixels(w.rem_size());
    let leading=parent.line_height.to_pixels(size.into(),w.rem_size());
    let text=w.text_system();
    let baseline=|font:&Font,size:Pixels| {let id=text.resolve_font(font);let ascent=f32::from(text.ascent(id,size)).round();let descent=f32::from(text.descent(id,size)).abs().round();(f32::from(leading)-ascent-descent)/2.+ascent};
    let base=baseline(&parent.to_run(0).font,size);let mut min=base;let mut max=base;
    for run in runs {let value=baseline(&run.font,run.font_size.unwrap_or(size));min=min.min(value);max=max.max(value);}
    leading+px(max-min)
}
impl RenderOnce for NativeInline {
    fn render(mut self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = self
            .scope
            .as_ref()
            .map(|s| format!("{}:{}:{}:{}", s.session, s.turn, s.surface, self.id))
            .unwrap_or_else(|| self.id.clone());
        let appearance = w.use_keyed_state(
            ElementId::Name(format!("markdown-link-state-{}-{key}", self.inline.live).into()),
            cx,
            |_, _| LinkAppearance::default(),
        );
        let failed = appearance.read(cx).failed.clone();
        let mut links = vec![];
        let mut decorations = vec![];
        for (range, original, anchor_id) in anchors(&self.inline) {
            let Some(mut url) = link_target(
                &original,
                self.cwd.as_ref().map(|p| p.to_string_lossy()).as_deref(),
            ) else {
                if !self.inline.live {
                    let mut offset = 0;
                    for run in &mut self.inline.runs {
                        let end = offset + run.len;
                        if offset < range.end && end > range.start {
                            run.underline = None;
                        }
                        offset = end;
                    }
                    decorations.push(crate::selection::InlineDecoration::DottedUnderline {
                        range,
                        color: self.theme.fg,
                    });
                }
                continue;
            };
            let http = url.starts_with("http://") || url.starts_with("https://");
            if http && !self.inline.live {
                if let Ok(parsed) = url::Url::parse(&url) {
                    url = parsed.to_string();
                }
            }
            let file = !http;
            let favicon = favicon_url(&url);
            let icon_size = if file { 14. } else { 12. };
            let has_icon = file
                || (http
                    && (!self.inline.live || (favicon.is_some() && !failed.contains(&anchor_id))));
            let left_padding = if file {
                23.
            } else if has_icon {
                16.
            } else {
                0.
            };
            let mut offset = 0;
            for run in &mut self.inline.runs {
                let end = offset + run.len;
                if offset < range.end && end > range.start {
                    let mut style = run.inline_box.unwrap_or(InlineTextBox {
                        baseline_offset: px(0.),
                        padding_left: px(0.),
                        padding_right: px(0.),
                        background_height: px(18.),
                        corner_radius: px(5.),
                    });
                    if offset == range.start {
                        style.padding_left += px(left_padding);
                    }
                    if file {
                        run.font_size = Some(px(self.inline.style.body() * 0.94));
                        run.color = self.theme.fg;
                        run.underline = None;
                        run.background_color = Some(self.theme.panel);
                        style.background_height = px(18.);
                        style.corner_radius = px(5.);
                        if end == range.end {
                            style.padding_right += px(5.);
                        }
                    }
                    if http && self.inline.style == MarkdownStyle::Thought {
                        run.color = self.theme.feedback.info;
                        if let Some(underline) = &mut run.underline {
                            underline.color = Some(run.color);
                        }
                    }
                    run.inline_box = Some(style);
                }
                offset = end;
            }
            if has_icon {
                let color = if file {
                    self.theme.fg
                } else {
                    self.theme.feedback.info.opacity(0.7)
                };
                let element = if file {
                    crate::assets::icon(
                        if self.inline.live {
                            "markdown-file-live.svg"
                        } else {
                            "file-text.svg"
                        },
                        14.,
                    )
                    .text_color(color)
                    .into_any_element()
                } else if let Some(favicon) = favicon.filter(|_| !failed.contains(&anchor_id)) {
                    let appearance = appearance.clone();
                    let live = self.inline.live;
                    img(favicon)
                        .size(px(12.))
                        .rounded(px(2.))
                        .with_fallback(move || {
                            if live {
                                let appearance = appearance.clone();
                                canvas(
                                    move |_, w, cx| {
                                        appearance.update(cx, |state, cx| {
                                            if state.failed.insert(anchor_id) {
                                                cx.notify();
                                                w.refresh();
                                            }
                                        });
                                    },
                                    |_, _, _, _| {},
                                )
                                .size(px(12.))
                                .into_any_element()
                            } else {
                                crate::assets::icon("globe.svg", 12.)
                                    .text_color(color)
                                    .into_any_element()
                            }
                        })
                        .into_any_element()
                } else {
                    crate::assets::icon("globe.svg", 12.)
                        .text_color(color)
                        .into_any_element()
                };
                decorations.push(crate::selection::InlineDecoration::Glyph {
                    index: range.start,
                    offset: point(px(-left_padding + if file { 5. } else { 0. }), px(5.)),
                    size: px(icon_size),
                    element,
                });
            }
            links.push((range, url));
        }
        let line_height=inline_line_height(&self.inline.runs,w);
        if let Some(scope) = self.scope.as_ref() {
            return div().line_height(line_height).child(crate::selection::text_semantic_decorated(
                scope,
                &self.id,
                self.inline.text,
                self.inline.runs,
                self.theme.feedback.info.opacity(0.22),
                links,
                self.semantics,
                decorations,
            )).into_any_element();
        }
        let content = self.inline.text;
        let text = StyledText::new(content.clone()).with_runs(self.inline.runs);
        let layout = text.layout().clone();
        let context_layout = layout.clone();
        let context_links = links.clone();
        let label = if links.is_empty() {
            text.into_any_element()
        } else {
            let ranges = links.iter().map(|(r, _)| r.clone()).collect();
            let urls = links.into_iter().map(|(_, u)| u).collect::<Vec<_>>();
            InteractiveText::new(ElementId::Name(self.id.into()), text)
                .on_click(ranges, move |index, w, cx| {
                    if let Some(url) = urls.get(index) {
                        w.dispatch_action(Box::new(crate::OpenLink { url: url.clone() }), cx)
                    }
                })
                .into_any_element()
        };
        crate::selection::decorate_text(label, layout, decorations)
            .line_height(line_height)
            .on_mouse_down(MouseButton::Right, move |event, w, cx| {
                let index = context_layout
                    .index_for_position(event.position)
                    .unwrap_or_else(|i| i);
                if let Some((range, url)) = context_links.iter().find(|(r, u)| {
                    r.contains(&index) && (u.starts_with("https://") || u.starts_with("http://"))
                }) {
                    w.dispatch_action(
                        Box::new(crate::selection::OpenLinkContext {
                            url: url.clone(),
                            label: content.get(range.clone()).unwrap_or("").trim().into(),
                            x: f32::from(event.position.x),
                            y: f32::from(event.position.y),
                        }),
                        cx,
                    );
                    cx.stop_propagation();
                }
            })
            .into_any_element()
    }
}
pub fn render(source: &str, theme: Theme) -> Div {
    render_in(source, theme, None)
}
pub fn render_in(source: &str, theme: Theme, cwd: Option<&Path>) -> Div {
    render_selectable(source, theme, cwd, None)
}
pub fn render_prompt(source: &str, theme: Theme, cwd: Option<&Path>) -> Div {
    render_native(source, theme, cwd, None, true)
}
pub fn render_selectable(
    source: &str,
    theme: Theme,
    cwd: Option<&Path>,
    scope: Option<&crate::selection::Scope>,
) -> Div {
    render_native(source, theme, cwd, scope, false)
}
pub fn render_selectable_styled(
    source: &str,
    theme: Theme,
    cwd: Option<&Path>,
    scope: Option<&crate::selection::Scope>,
    style: MarkdownStyle,
) -> Div {
    let mut blocks = parse(source, theme);
    apply_style(&mut blocks, style, theme);
    render_blocks(blocks, theme, cwd, scope, style)
}
fn apply_style(blocks: &mut [Block], style: MarkdownStyle, theme: Theme) {
    fn inline(value: &mut Inline, style: MarkdownStyle, theme: Theme) {
        value.style = style;
        if style == MarkdownStyle::Assistant {
            return;
        }
        for run in &mut value.runs {
            run.letter_spacing = px(0.);
            let code = run.font_size == Some(px(13.)) && run.inline_box.is_some();
            run.color = if code { theme.fg } else { theme.muted };
            if let Some(underline) = &mut run.underline {
                underline.color = Some(run.color);
            }
            if code {
                run.font_size = Some(px(11.7));
                run.background_color = Some(theme.panel.opacity(0.7));
                if let Some(b) = &mut run.inline_box {
                    b.padding_left = px(4.095);
                    b.padding_right = px(4.095);
                    b.background_height = px(16.34);
                    b.corner_radius = px(4.);
                }
            }
        }
    }
    for block in blocks {
        match block {
            Block::Text { inline: value, .. } => inline(value, style, theme),
            Block::Table(rows, _) => {
                for row in rows {
                    for cell in row {
                        inline(cell, style, theme)
                    }
                }
            }
            Block::Details { blocks, .. } => apply_style(blocks, style, theme),
            _ => {}
        }
    }
}
struct StreamingSurface {
    source: String,
    parser: streaming::Parser,
    html: String,
    touched: std::time::Instant,
}
type StreamingKey = (usize, String, String, String);
thread_local! { static STREAMING:std::cell::RefCell<std::collections::HashMap<StreamingKey,StreamingSurface>>=Default::default(); }
fn streaming_key(scope: &crate::selection::Scope) -> StreamingKey {
    (
        std::rc::Rc::as_ptr(&scope.state) as usize,
        scope.session.clone(),
        scope.turn.clone(),
        scope.surface.clone(),
    )
}
/// Live renderer: append only to the original incremental parser, including its
/// withheld-markup and plain held-character rules. Settled content uses remend.
pub fn render_streaming(
    source: &str,
    theme: Theme,
    cwd: Option<&Path>,
    scope: &crate::selection::Scope,
) -> Div {
    let fragment = STREAMING.with(|cache| {
        let mut cache = cache.borrow_mut();
        let key = streaming_key(scope);
        if cache.len() > 256 {
            if let Some(old) = cache
                .iter()
                .min_by_key(|(_, v)| v.touched)
                .map(|(k, _)| k.clone())
            {
                cache.remove(&old);
            }
        }
        let surface = cache.entry(key).or_insert_with(|| StreamingSurface {
            source: String::new(),
            parser: Default::default(),
            html: String::new(),
            touched: std::time::Instant::now(),
        });
        surface.touched = std::time::Instant::now();
        if !source.starts_with(&surface.source) {
            surface.source.clear();
            surface.parser = Default::default();
            surface.html.clear();
        }
        if source.len() > surface.source.len() {
            surface.parser.write(&source[surface.source.len()..]);
            surface.source = source.to_owned();
            surface.html = surface.parser.snapshot(true).html();
        }
        surface.html.clone()
    });
    render_blocks(
        parse_events(html::from_fragment(&fragment), theme, false, true),
        theme,
        cwd,
        Some(scope),
        MarkdownStyle::Assistant,
    )
}
/// Release one window's live parser when its surface hands off to settled text.
pub fn release_stream(scope: &crate::selection::Scope) {
    STREAMING.with(|cache| {
        cache.borrow_mut().remove(&streaming_key(scope));
    });
}
fn render_native(
    source: &str,
    theme: Theme,
    cwd: Option<&Path>,
    scope: Option<&crate::selection::Scope>,
    preserve_newlines: bool,
) -> Div {
    render_blocks(
        parse_with_breaks(source, theme, preserve_newlines),
        theme,
        cwd,
        scope,
        MarkdownStyle::Assistant,
    )
}
fn render_blocks(
    blocks: Vec<Block>,
    theme: Theme,
    cwd: Option<&Path>,
    scope: Option<&crate::selection::Scope>,
    style: MarkdownStyle,
) -> Div {
    let mut out = div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .text_size(px(style.body()))
        .text_color(style.color(theme))
        .line_height(px(style.leading()));
    let count = blocks.len();
    let list_flags = blocks
        .iter()
        .map(|b| matches!(b,Block::Text{depth,..}if *depth>0))
        .collect::<Vec<_>>();
    let mut previous_bottom = 0_f32;
    let mut previous_list = false;
    let mut previous_code = false;
    for (index, block) in blocks.into_iter().enumerate() {
        let list = matches!(&block,Block::Text{depth,..}if *depth>0);
        let code = matches!(&block, Block::Code { .. });
        let (top, bottom) = if style == MarkdownStyle::Thought {
            match &block {
                Block::Text {
                    heading,
                    depth,
                    quote,
                    ..
                } if *heading > 0 => (if *heading <= 2 { 24. } else { 16. }, 8.),
                Block::Text { depth, quote, .. } if *depth > 0 => (
                    0.,
                    if list_flags.get(index + 1) == Some(&true) {
                        0.
                    } else {
                        16.
                    },
                ),
                Block::Text { quote, .. } if *quote > 0 => (0., 16.),
                Block::Text { .. } => (0., 16.),
                Block::Code { .. } | Block::Table(..) => (8., 8.),
                Block::Rule => (24., 24.),
                Block::Image { .. } | Block::Details { .. } => (0., 16.),
            }
        } else {
            match &block {
                Block::Text {
                    heading,
                    quote,
                    depth,
                    ..
                } => {
                    if *heading > 0 {
                        (16., 6.)
                    } else if *quote > 0 {
                        (8., 8.)
                    } else if *depth > 0 {
                        (if previous_list { 0. } else { 3. }, 0.)
                    } else {
                        (3., 3.)
                    }
                }
                Block::Code { .. } | Block::Table(_, _) | Block::Image { .. } => (8., 8.),
                Block::Rule => (12., 12.),
                Block::Details { .. } => (0., 16.),
            }
        };
        let gap = if index == 0 {
            0.
        } else {
            previous_bottom.max(top)
        };
        previous_bottom = if list && style == MarkdownStyle::Assistant {
            0.
        } else {
            bottom
        };
        let mut scoped = scope.cloned();
        if let Some(scope) = &mut scoped {
            scope.separator = if list || previous_list || previous_code {
                "\n"
            } else {
                "\n\n"
            };
        }
        previous_list = list;
        previous_code = code;
        match block {
            Block::Text {
                mut inline,
                heading,
                quote,
                depth,
                prefix,
            } => {
                if heading > 0 {
                    for run in &mut inline.runs {
                        run.font.weight = FontWeight::SEMIBOLD;
                    }
                }
                let line_height = inline
                    .runs
                    .iter()
                    .filter_map(|r| r.inline_box.map(|b| f32::from(b.background_height)))
                    .fold(style.leading(), f32::max);
                let mut el = div()
                    .line_height(px(line_height))
                    .relative()
                    .w_full()
                    .min_w_0()
                    .mt(px(gap))
                    .when(heading > 0, |d| {
                        d.text_size(px(if style == MarkdownStyle::Thought {
                            13.
                        } else if heading < 3 {
                            15.
                        } else {
                            14.
                        }))
                        .line_height(px(24.))
                    })
                    .when(quote > 0, |d| {
                        d.pl_3()
                            .border_l_2()
                            .border_color(theme.border)
                            .text_color(theme.muted)
                    })
                    .when(depth > 0, |d| {
                        if style == MarkdownStyle::Thought {
                            d.py(px(4.))
                                .pl(px(13. + 24. * depth.saturating_sub(1) as f32))
                        } else {
                            d.pl(px(20. * depth as f32))
                        }
                    });
                if !prefix.is_empty() {
                    el = el.child(
                        div()
                            .absolute()
                            .left(px((if style == MarkdownStyle::Thought {
                                24.
                            } else {
                                20.
                            }) * depth.saturating_sub(1) as f32))
                            .when(style == MarkdownStyle::Thought, |d| d.top(px(4.)))
                            .w(px(14.))
                            .text_right()
                            .child(prefix),
                    );
                }
                out = out.child(el.child(inline_element(
                    inline,
                    format!("md-text-{index}"),
                    scoped.as_ref(),
                    theme,
                    cwd,
                    if heading > 0 {
                        crate::selection::TextSemantics::Heading(heading)
                    } else if depth > 0 {
                        crate::selection::TextSemantics::ListItem
                    } else if quote > 0 {
                        crate::selection::TextSemantics::Blockquote
                    } else {
                        crate::selection::TextSemantics::Paragraph
                    },
                )));
            }
            Block::Rule => out = out.child(div().h(px(1.)).bg(theme.border).mt(px(gap))),
            Block::Code {
                language: _,
                text,
                depth,
                quote,
            } => {
                let mut scope = scoped.clone();
                if let Some(scope) = &mut scope {
                    scope.surface = format!("{}-code-{index}", scope.surface)
                }
                out = out.child(
                    div()
                        .mt(px(gap))
                        .ml(px(20. * depth as f32 + 14. * quote as f32))
                        .rounded_lg()
                        .border_1()
                        .border_color(theme.border.opacity(0.6))
                        .bg(theme.panel.opacity(0.6))
                        .overflow_hidden()
                        .child(
                            div()
                                .id(("code-block", index))
                                .overflow_x_scroll()
                                .child(plain_code(&text, theme, scope.as_ref(), style)),
                        ),
                );
            }
            Block::Table(rows, alignments) => {
                out = out.child(NativeTable {
                    style,
                    rows,
                    alignments,
                    theme,
                    scope: scoped.clone(),
                    index,
                    gap,
                    cwd: cwd.map(Path::to_path_buf),
                });
            }
            Block::Details {
                summary,
                blocks,
                open,
            } => {
                out = out.child(Details {
                    style,
                    key: format!(
                        "md-details-{}-{index}",
                        scope
                            .map(|s| format!("{}:{}:{}", s.session, s.turn, s.surface))
                            .unwrap_or_default()
                    ),
                    summary,
                    blocks,
                    open,
                    theme,
                    cwd: cwd.map(Path::to_path_buf),
                    scope: scoped.clone(),
                });
            }
            Block::Image { url, alt, title } => {
                let source = image_source(&url, cwd);
                let link = url.clone();
                let mut image = div()
                    .id(("md-image", index))
                    .mt(px(gap))
                    .cursor_pointer()
                    .on_click(move |_, w, cx| {
                        w.dispatch_action(Box::new(crate::OpenLink { url: link.clone() }), cx)
                    });
                match source {
                    Some(source) => {
                        image = image.child(
                            img(source)
                                .max_w_full()
                                .max_h(px(400.))
                                .object_fit(ObjectFit::Contain)
                                .rounded_lg(),
                        )
                    }
                    None => image = image.child(alt),
                }
                if !title.is_empty() {
                    image = image.child(
                        div()
                            .text_size(px(11.))
                            .line_height(px(20.))
                            .text_color(theme.subtle)
                            .child(title),
                    );
                }
                out = out.child(image);
            }
        }
    }
    let _ = count;
    out
}
#[derive(IntoElement)]
struct NativeTable {
    style: MarkdownStyle,
    rows: Vec<Vec<Inline>>,
    alignments: Vec<pulldown_cmark::Alignment>,
    theme: Theme,
    scope: Option<crate::selection::Scope>,
    index: usize,
    gap: f32,
    cwd: Option<std::path::PathBuf>,
}
impl RenderOnce for NativeTable {
    fn render(self, w: &mut Window, _: &mut App) -> impl IntoElement {
        let Self {
            style,
            rows,
            alignments,
            theme,
            scope,
            index,
            gap,
            cwd,
        } = self;
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let inset: f32 = if style == MarkdownStyle::Thought {
            32.
        } else {
            17.
        };
        let font_size = if style == MarkdownStyle::Thought {
            14.
        } else {
            13.
        };
        let mut widths = vec![inset; columns];
        for (row_index, row) in rows.iter().enumerate() {
            for (i, cell) in row.iter().enumerate() {
                let mut runs = cell.runs.clone();
                if row_index == 0 {
                    for run in &mut runs {
                        run.font.weight = FontWeight::SEMIBOLD;
                    }
                }
                let width = f32::from(
                    w.text_system()
                        .shape_line(cell.text.clone().into(), px(font_size), &runs, None)
                        .width,
                );
                widths[i] = widths[i].max(width + inset);
            }
        }
        let total = widths.iter().sum::<f32>().max(1.);
        let row_count = rows.len();
        let mut table = div()
            .w_full()
            .min_w(px(total))
            .when(style == MarkdownStyle::Assistant, |d| {
                d.border_1().border_color(theme.border.opacity(0.6))
            })
            .flex()
            .flex_col();
        for (row_index, row) in rows.into_iter().enumerate() {
            let mut line = div().flex().w_full().when(
                row_index + 1 < row_count && (style == MarkdownStyle::Assistant || row_index > 0),
                |d| d.border_b_1().border_color(theme.border.opacity(0.6)),
            );
            for (col_index, mut cell) in row.into_iter().enumerate() {
                if row_index == 0 {
                    for run in &mut cell.runs {
                        run.font.weight = FontWeight::SEMIBOLD;
                    }
                }
                let mut scope = scope.clone();
                if let Some(scope) = &mut scope {
                    scope.separator = "";
                }
                line = line.child(
                    div()
                        .w(relative(widths[col_index] / total))
                        .min_w_0()
                        .flex_shrink_0()
                        .when(
                            col_index + 1 < columns && style == MarkdownStyle::Assistant,
                            |d| d.border_r_1().border_color(theme.border.opacity(0.6)),
                        )
                        .px(px(if style == MarkdownStyle::Thought {
                            16.
                        } else {
                            8.
                        }))
                        .py(px(if style == MarkdownStyle::Thought {
                            8.
                        } else {
                            4.
                        }))
                        .when(
                            alignments.get(col_index) == Some(&pulldown_cmark::Alignment::Center),
                            |d| d.text_center(),
                        )
                        .when(
                            alignments.get(col_index) == Some(&pulldown_cmark::Alignment::Right),
                            |d| d.text_right(),
                        )
                        .text_size(px(font_size))
                        .line_height(px(20.))
                        .when(row_index == 0 && style == MarkdownStyle::Assistant, |d| {
                            d.bg(theme.panel.opacity(0.8))
                        })
                        .child(inline_element(
                            cell,
                            format!("md-table-{index}-{row_index}-{col_index}"),
                            scope.as_ref(),
                            theme,
                            cwd.as_deref(),
                            crate::selection::TextSemantics::Cell,
                        )),
                );
            }
            table = table.child(line);
        }
        div()
            .id(("markdown-table", index))
            .w_full()
            .overflow_x_scroll()
            .mt(px(gap))
            .child(table)
    }
}

fn plain_code(
    source: &str,
    theme: Theme,
    scope: Option<&crate::selection::Scope>,
    style: MarkdownStyle,
) -> Div {
    let leading = if style == MarkdownStyle::Thought {
        20.
    } else {
        22.
    };
    let mut body = div()
        .flex()
        .flex_col()
        .font_family("Menlo")
        .text_size(px(if style == MarkdownStyle::Thought {
            12.
        } else {
            13.
        }))
        .line_height(px(leading))
        .px_3()
        .py_2();
    for (index, line) in source
        .strip_suffix('\n')
        .unwrap_or(source)
        .split('\n')
        .enumerate()
    {
        let run = TextRun {
            inline_box: None,
            font_size: None,
            len: line.len(),
            font: font("Menlo"),
            color: style.color(theme),
            background_color: None,
            underline: None,
            strikethrough: None,
            letter_spacing: px(style.tracking()),
        };
        let text = if let Some(scope) = scope {
            let mut scope = scope.clone();
            if index > 0 {
                scope.separator = "\n";
            }
            crate::selection::text_semantic(
                &scope,
                &format!("line-{index}"),
                line.into(),
                vec![run],
                theme.feedback.info.opacity(0.22),
                vec![],
                crate::selection::TextSemantics::Code,
            )
        } else {
            StyledText::new(line.to_owned())
                .with_runs(vec![run])
                .into_any_element()
        };
        body = body.child(div().min_h(px(leading)).whitespace_nowrap().child(text));
    }
    body
}
fn image_source(url: &str, cwd: Option<&Path>) -> Option<ImageSource> {
    if let Some(data) = url.strip_prefix("data:image/") {
        let (header, bytes) = data.split_once(",")?;
        let format = match header.split(';').next()? {
            "png" => ImageFormat::Png,
            "jpeg" | "jpg" => ImageFormat::Jpeg,
            "gif" => ImageFormat::Gif,
            "webp" => ImageFormat::Webp,
            "svg+xml" => ImageFormat::Svg,
            _ => return None,
        };
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(bytes)
            .ok()?;
        return Some(ImageSource::Image(Arc::new(Image::from_bytes(
            format, bytes,
        ))));
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        return Some(url.to_owned().into());
    }
    if let Ok(parsed) = url::Url::parse(url) {
        if let Ok(path) = parsed.to_file_path() {
            return Some(path.into());
        }
    }
    cwd.map(|cwd| cwd.join(url).into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn native_gfm_preserves_content_links_tables_and_code() {
        let source = "# Title\n\n**Bold** and *italic* [link](https://example.com).\n\n- [x] done\n\n```rust\nlet x = 1;\n```\n\n| Name | Value |\n| --- | --- |\n| a | b |";
        let blocks = parse(source, Theme::new(false));
        assert!(
            blocks
                .iter()
                .any(|b| matches!(b,Block::Text{inline,heading:1,..} if inline.text=="Title"))
        );
        assert!(blocks.iter().any(|b|matches!(b,Block::Text{inline,..} if inline.links.iter().any(|(_,u,_)|u=="https://example.com"))));
        assert!(blocks.iter().any(
            |b| matches!(b,Block::Code{language,text,..} if language=="rust"&&text=="let x = 1;\n")
        ));
        assert!(
            blocks
                .iter()
                .any(|b| matches!(b,Block::Table(rows,_) if rows.len()==2&&rows[1][1].text=="b"))
        );
    }
}

#[derive(IntoElement)]
struct Details {
    style: MarkdownStyle,
    key: String,
    summary: String,
    blocks: Vec<Block>,
    open: bool,
    theme: Theme,
    cwd: Option<std::path::PathBuf>,
    scope: Option<crate::selection::Scope>,
}
struct DetailsState {
    open: bool,
    focus: FocusHandle,
}
impl RenderOnce for Details {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = w.use_keyed_state(ElementId::Name(self.key.clone().into()), cx, |_, cx| {
            DetailsState {
                open: self.open,
                focus: cx.focus_handle(),
            }
        });
        let is_open = state.read(cx).open;
        let focus = state.read(cx).focus.clone();
        let click = state.clone();
        let key = state.clone();
        div()
            .child(
                div()
                    .id(ElementId::Name(self.key.into()))
                    .track_focus(&focus)
                    .cursor_pointer()
                    .flex()
                    .gap_1()
                    .child(if is_open { "▾" } else { "▸" })
                    .child(self.summary)
                    .on_click(move |_, w, cx| {
                        click.update(cx, |state, cx| {
                            w.focus(&state.focus);
                            state.open = !state.open;
                            cx.notify()
                        })
                    })
                    .on_key_down(move |e, _, cx| {
                        if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                            key.update(cx, |state, cx| {
                                state.open = !state.open;
                                cx.notify()
                            });
                            cx.stop_propagation();
                        }
                    }),
            )
            .when(is_open, |d| {
                d.child(
                    render_blocks(
                        self.blocks,
                        self.theme,
                        self.cwd.as_deref(),
                        self.scope.as_ref(),
                        self.style,
                    )
                    .mt(px(3.))
                    .mb(px(3.)),
                )
            })
    }
}

#[cfg(test)]
mod edge_tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn links_keep_anchor_identity_and_favicon_origin_rules() {
        let blocks = parse(
            "[**bold** link](https://example.com/a)[next](https://example.com/a)",
            Theme::new(false),
        );
        let Block::Text { inline, .. } = &blocks[0] else {
            panic!("paragraph")
        };
        let links = anchors(inline);
        assert_eq!(links.len(), 2);
        assert_eq!(&inline.text[links[0].0.clone()], "bold link");
        assert_eq!(&inline.text[links[1].0.clone()], "next");
        assert_eq!(
            favicon_url("https://user:password@example.com:8443/path?q=1#h"),
            Some("https://example.com:8443/favicon.ico".into())
        );
        assert_eq!(favicon_url("http://example.com"), None);
        assert_eq!(favicon_url("file:///tmp/a"), None);
        assert_eq!(favicon_url("not a url"), None);
    }
    #[::core::prelude::v1::test]
    fn settled_thought_typography_matches_original_computed_styles() {
        let original:serde_json::Value=serde_json::from_str(include_str!("../tests/fixtures/markdown-thought-styles.json")).unwrap();
        let paragraph=original["settled"].as_array().unwrap().iter().find(|v|v["tag"]=="P").unwrap();
        let code=original["settled"].as_array().unwrap().iter().find(|v|v["tag"]=="CODE").unwrap();
        let number=|v:&serde_json::Value|v.as_str().unwrap().trim_end_matches("px").parse::<f32>().unwrap();
        let style=MarkdownStyle::Thought;
        assert_eq!(style.body(),number(&paragraph["style"]["fontSize"]));
        assert_eq!(style.leading(),number(&paragraph["style"]["lineHeight"]));
        assert_eq!(paragraph["style"]["letterSpacing"],"normal");assert_eq!(style.tracking(),0.);
        let theme=Theme::new(false);let mut blocks=parse("Plain thought with **bold** and `code`.",theme);apply_style(&mut blocks,style,theme);
        let Block::Text{inline,..}=&blocks[0]else{panic!("thought paragraph")};
        let code_run=inline.runs.iter().find(|r|r.font_size.is_some()).unwrap();
        assert_eq!(f32::from(code_run.font_size.unwrap()),number(&code["style"]["fontSize"]));
        assert_eq!(f32::from(code_run.inline_box.unwrap().padding_left),number(&code["style"]["paddingLeft"]));
        assert_eq!(code_run.color,theme.fg);assert_eq!(inline.runs[0].color,theme.muted);
        let live=original["live"].as_array().unwrap().iter().find(|v|v["tag"]=="P").unwrap();
        assert_eq!(MarkdownStyle::Assistant.body(),number(&live["style"]["fontSize"]));
        assert_eq!(MarkdownStyle::Assistant.leading(),number(&live["style"]["lineHeight"]));
        assert_eq!(live["style"]["color"],"rgb(20, 20, 20)");
    }
    fn all_text(blocks: &[Block]) -> String {
        let mut out = String::new();
        for b in blocks {
            match b {
                Block::Text { inline, .. } => out.push_str(&inline.text),
                Block::Code { text, .. } => out.push_str(text),
                Block::Table(rows, _) => {
                    for row in rows {
                        for cell in row {
                            out.push_str(&cell.text)
                        }
                    }
                }
                Block::Details {
                    summary, blocks, ..
                } => {
                    out.push_str(summary);
                    out.push_str(&all_text(blocks));
                }
                Block::Image { alt, .. } => out.push_str(alt),
                _ => {}
            }
        }
        out
    }
    fn compact(s: &str) -> String {
        s.chars().filter(|c| !c.is_whitespace()).collect()
    }
    #[::core::prelude::v1::test]
    fn completed_html_footnotes_lists_and_tables_match_original_visible_text() {
        let fixtures: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../tests/fixtures/markdown-edges.json")).unwrap();
        let original: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../tests/fixtures/markdown-edges-original.json"
        ))
        .unwrap();
        for input in &fixtures {
            let expected = original.iter().find(|v| v["id"] == input["id"]).unwrap();
            let expected = expected["text"].as_str().unwrap().replace("Footnotes", "");
            let got = all_text(&parse(input["text"].as_str().unwrap(), Theme::new(true)));
            assert_eq!(compact(&got), compact(&expected), "case {}", input["id"]);
        }
    }
    #[::core::prelude::v1::test]
    fn nested_code_keeps_list_inset_and_table_keeps_alignment() {
        let blocks = parse(
            "1. Outer\n\n   ```rs\n   let x=1;\n   ```\n\n|L|C|R|\n|:--|:-:|--:|\n|a|b|c|",
            Theme::new(false),
        );
        assert!(
            blocks
                .iter()
                .any(|b| matches!(b, Block::Code { depth: 1, .. }))
        );
        let table = blocks
            .iter()
            .find_map(|b| {
                if let Block::Table(_, a) = b {
                    Some(a)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(
            &table[..3],
            &[
                pulldown_cmark::Alignment::Left,
                pulldown_cmark::Alignment::Center,
                pulldown_cmark::Alignment::Right
            ]
        );
    }
    #[::core::prelude::v1::test]
    fn inline_code_has_original_size_and_font() {
        let blocks = parse("body `code`", Theme::new(false));
        let Block::Text { inline, .. } = &blocks[0] else {
            panic!()
        };
        assert_eq!(inline.runs.last().unwrap().font_size, Some(px(13.)));
        assert_eq!(inline.runs.last().unwrap().font.family.as_ref(), "Menlo");
    }
}

// The original Backchat MarkdownAnchor intentionally makes fragments, queries,
// mailto and cwd-less relatives inert. It does not use default browser navigation.
fn link_target(url: &str, cwd: Option<&str>) -> Option<String> {
    let value = url.trim();
    if value.is_empty() {
        return None;
    }
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        let colon = value.find(':').unwrap();
        return Some(format!("{}{}", &lower[..colon], &value[colon..]));
    }
    if lower.starts_with("file://") {
        return Some(decode_uri(&value[7..]));
    }
    let drive = |s: &str| {
        s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && s.as_bytes().get(1) == Some(&b':')
            && s.as_bytes()
                .get(2)
                .is_some_and(|c| matches!(c, b'/' | b'\\'))
    };
    if value.starts_with('/') || drive(value) || value.starts_with("\\\\") {
        return Some(decode_uri(value));
    }
    if value.starts_with('#') || value.starts_with('?') || lower.starts_with("mailto:") {
        return None;
    }
    let cwd = cwd?;
    let windows =
        drive(cwd) || cwd.starts_with("\\\\") || (cwd.contains('\\') && !cwd.contains('/'));
    let base = cwd.trim_end_matches(['\\', '/']);
    let mut relative = decode_uri(value);
    if relative.starts_with("./") || relative.starts_with(".\\") {
        relative = relative[2..].into()
    }
    if windows {
        relative = relative.replace('/', "\\")
    }
    Some(format!(
        "{base}{}{relative}",
        if windows { "\\" } else { "/" }
    ))
}
fn decode_uri(s: &str) -> String {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let Some(hex) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            else {
                return s.into();
            };
            out.push(hex);
            i += 3
        } else {
            out.push(bytes[i]);
            i += 1
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.into())
}
