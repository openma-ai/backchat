//! GFM text is parsed and laid out natively. No HTML document or webview is involved.
use crate::theme::Theme;
use gpui::prelude::*;
use gpui::*;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::{ops::Range, path::Path, sync::Arc};
#[derive(Default, Clone)]
struct Inline {
    text: String,
    runs: Vec<TextRun>,
    links: Vec<(Range<usize>, String)>,
}
#[derive(Default, Clone)]
struct Marks {
    strong: u8,
    emphasis: u8,
    strike: u8,
    link: Option<String>,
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
    },
    Rule,
    Image {
        url: String,
        alt: String,
        title: String,
    },
    Table(Vec<Vec<Inline>>),
}
fn append(inline: &mut Inline, text: &str, marks: &Marks, code: bool, theme: Theme) {
    if text.is_empty() {
        return;
    }
    let start = inline.text.len();
    inline.text.push_str(text);
    let mut font = font(if code { "Menlo" } else { ".AppleSystemUIFont" });
    font.weight = if marks.strong > 0 {
        FontWeight::SEMIBOLD
    } else {
        FontWeight(430.)
    };
    if marks.emphasis > 0 {
        font.style = FontStyle::Italic
    }
    inline.runs.push(TextRun {
        letter_spacing: if code { px(0.) } else { px(-0.28) },
        len: text.len(),
        font,
        color: theme.fg,
        background_color: code.then_some(theme.panel),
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
        inline.links.push((start..inline.text.len(), link.clone()));
    }
}
fn parse(source: &str, theme: Theme) -> Vec<Block> {
    parse_with_breaks(source, theme, false)
}
fn parse_with_breaks(source: &str, theme: Theme, preserve_newlines: bool) -> Vec<Block> {
    let mut blocks = vec![];
    let mut inline = Inline::default();
    let mut marks = Marks::default();
    let (mut heading, mut quote) = (0u8, 0usize);
    let mut lists: Vec<Option<u64>> = vec![];
    let mut prefix = String::new();
    let mut code: Option<(String, String)> = None;
    let mut image: Option<(String, String, String)> = None;
    let mut table: Option<Vec<Vec<Inline>>> = None;
    let mut cells = vec![];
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
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_GFM;
    for event in Parser::new_ext(source, options) {
        match event {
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
            Event::Start(Tag::Link { dest_url, .. }) => marks.link = Some(dest_url.to_string()),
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
                    blocks.push(Block::Code { language, text });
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
            Event::Start(Tag::Table(_)) => {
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
                    blocks.push(Block::Table(table));
                }
            }
            Event::Text(text) => {
                if let Some((_, content)) = &mut code {
                    content.push_str(&text)
                } else if let Some((_, alt, _)) = &mut image {
                    alt.push_str(&text)
                } else {
                    append(&mut inline, &text, &marks, false, theme)
                }
            }
            Event::Code(text) => append(&mut inline, &text, &marks, true, theme),
            Event::SoftBreak => append(
                &mut inline,
                if preserve_newlines { "\n" } else { " " },
                &marks,
                false,
                theme,
            ),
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
) -> AnyElement {
    if let Some(scope) = scope {
        return crate::selection::text(
            scope,
            &id,
            inline.text,
            inline.runs,
            theme.feedback.info.opacity(0.22),
            inline.links,
        );
    }
    let text = StyledText::new(inline.text).with_runs(inline.runs);
    if inline.links.is_empty() {
        text.into_any_element()
    } else {
        let ranges = inline.links.iter().map(|(r, _)| r.clone()).collect();
        let urls = inline.links.into_iter().map(|(_, u)| u).collect::<Vec<_>>();
        InteractiveText::new(ElementId::Name(id.into()), text)
            .on_click(ranges, move |index, w, cx| {
                if let Some(url) = urls.get(index) {
                    w.dispatch_action(Box::new(crate::OpenLink { url: url.clone() }), cx)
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
fn render_native(
    source: &str,
    theme: Theme,
    cwd: Option<&Path>,
    scope: Option<&crate::selection::Scope>,
    preserve_newlines: bool,
) -> Div {
    let mut out = div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .text_size(px(14.))
        .line_height(px(21.));
    let blocks = parse_with_breaks(source, theme, preserve_newlines);
    let count = blocks.len();
    let mut previous_bottom = 0_f32;
    let mut previous_list = false;
    let mut previous_code = false;
    for (index, block) in blocks.into_iter().enumerate() {
        let list = matches!(&block,Block::Text{depth,..}if *depth>0);
        let code = matches!(&block, Block::Code { .. });
        let (top, bottom) = match &block {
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
            Block::Code { .. } | Block::Table(_) | Block::Image { .. } => (8., 8.),
            Block::Rule => (12., 12.),
        };
        let gap = if index == 0 {
            0.
        } else {
            previous_bottom.max(top)
        };
        previous_bottom = if list { 0. } else { bottom };
        let mut scoped = scope.cloned();
        if let Some(scope) = &mut scoped {
            scope.separator = if list || previous_list || previous_code {
                "\n"
            } else {
                ""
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
                let mut el = div()
                    .relative()
                    .w_full()
                    .min_w_0()
                    .mt(px(gap))
                    .when(heading > 0, |d| {
                        d.text_size(px(if heading < 3 { 15. } else { 14. }))
                            .line_height(px(24.))
                    })
                    .when(quote > 0, |d| {
                        d.pl_3()
                            .border_l_2()
                            .border_color(theme.border)
                            .text_color(theme.muted)
                    })
                    .when(depth > 0, |d| d.pl(px(20. * depth as f32)));
                if !prefix.is_empty() {
                    el = el.child(
                        div()
                            .absolute()
                            .left(px(20. * depth.saturating_sub(1) as f32))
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
                )));
            }
            Block::Rule => out = out.child(div().h(px(1.)).bg(theme.border).mt(px(gap))),
            Block::Code { language: _, text } => {
                let mut scope = scoped.clone();
                if let Some(scope) = &mut scope {
                    scope.surface = format!("{}-code-{index}", scope.surface)
                }
                out = out.child(
                    div()
                        .mt(px(gap))
                        .rounded_lg()
                        .border_1()
                        .border_color(theme.border.opacity(0.6))
                        .bg(theme.panel.opacity(0.6))
                        .overflow_hidden()
                        .child(
                            div()
                                .id(("code-block", index))
                                .overflow_x_scroll()
                                .child(plain_code(&text, theme, scope.as_ref())),
                        ),
                );
            }
            Block::Table(rows) => {
                let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
                let mut widths = vec![17_f32; columns];
                for (row_index, row) in rows.iter().enumerate() {
                    for (i, cell) in row.iter().enumerate() {
                        let mut runs = cell.runs.clone();
                        if row_index == 0 {
                            for run in &mut runs {
                                run.font.weight = FontWeight::SEMIBOLD;
                            }
                        }
                        let width = scope
                            .map(|s| measure_cell(&cell.text, &runs, &s.text_system))
                            .unwrap_or(cell.text.chars().count() as f32 * 7.);
                        widths[i] = widths[i].max(width + 17.);
                    }
                }
                let total = widths.iter().sum::<f32>().max(1.);
                let row_count = rows.len();
                let mut table = div()
                    .w_full()
                    .min_w(px(total))
                    .border_1()
                    .border_color(theme.border.opacity(0.6))
                    .flex()
                    .flex_col();
                for (row_index, row) in rows.into_iter().enumerate() {
                    let mut line = div().flex().w_full().when(row_index + 1 < row_count, |d| {
                        d.border_b_1().border_color(theme.border.opacity(0.6))
                    });
                    for (col_index, mut cell) in row.into_iter().enumerate() {
                        if row_index == 0 {
                            for run in &mut cell.runs {
                                run.font.weight = FontWeight::SEMIBOLD;
                            }
                        }
                        let mut scope = scoped.clone();
                        if let Some(scope) = &mut scope {
                            scope.separator = "";
                        }
                        line = line.child(
                            div()
                                .w(relative(widths[col_index] / total))
                                .min_w_0()
                                .flex_shrink_0()
                                .when(col_index + 1 < columns, |d| {
                                    d.border_r_1().border_color(theme.border.opacity(0.6))
                                })
                                .px_2()
                                .py_1()
                                .text_size(px(13.))
                                .line_height(px(20.))
                                .when(row_index == 0, |d| d.bg(theme.panel.opacity(0.8)))
                                .child(inline_element(
                                    cell,
                                    format!("md-table-{index}-{row_index}-{col_index}"),
                                    scope.as_ref(),
                                    theme,
                                )),
                        );
                    }
                    table = table.child(line);
                }
                out = out.child(
                    div()
                        .id(("markdown-table", index))
                        .w_full()
                        .overflow_x_scroll()
                        .mt(px(gap))
                        .child(table),
                );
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
fn measure_cell(text: &str, runs: &[TextRun], system: &TextSystem) -> f32 {
    let mut start = 0;
    let mut width = 0.;
    for run in runs {
        let end = (start + run.len).min(text.len());
        let id = system.resolve_font(&run.font);
        for c in text[start..end].chars() {
            width += system
                .advance(id, px(13.), c)
                .map(|a| f32::from(a.width))
                .unwrap_or(7.)
                + f32::from(run.letter_spacing);
        }
        start = end;
    }
    width
}
fn plain_code(source: &str, theme: Theme, scope: Option<&crate::selection::Scope>) -> Div {
    let mut body = div()
        .flex()
        .flex_col()
        .font_family("Menlo")
        .text_size(px(13.))
        .line_height(px(22.))
        .px_3()
        .py_2();
    for (index, line) in source
        .strip_suffix('\n')
        .unwrap_or(source)
        .split('\n')
        .enumerate()
    {
        let run = TextRun {
            len: line.len(),
            font: font("Menlo"),
            color: theme.fg,
            background_color: None,
            underline: None,
            strikethrough: None,
            letter_spacing: px(-0.28),
        };
        let text = if let Some(scope) = scope {
            let mut scope = scope.clone();
            if index > 0 {
                scope.separator = "\n";
            }
            crate::selection::text(
                &scope,
                &format!("line-{index}"),
                line.into(),
                vec![run],
                theme.feedback.info.opacity(0.22),
                vec![],
            )
        } else {
            StyledText::new(line.to_owned())
                .with_runs(vec![run])
                .into_any_element()
        };
        body = body.child(div().min_h(px(22.)).whitespace_nowrap().child(text));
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
        assert!(blocks.iter().any(|b|matches!(b,Block::Text{inline,..} if inline.links.iter().any(|(_,u)|u=="https://example.com"))));
        assert!(blocks.iter().any(
            |b| matches!(b,Block::Code{language,text} if language=="rust"&&text=="let x = 1;\n")
        ));
        assert!(
            blocks
                .iter()
                .any(|b| matches!(b,Block::Table(rows) if rows.len()==2&&rows[1][1].text=="b"))
        );
    }
}
