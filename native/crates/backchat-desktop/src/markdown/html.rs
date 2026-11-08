//! Parse Markdown and sanitized raw HTML through a real HTML5 tree. No scripts,
//! CSS, events, or DOM code are executed; only supported presentation nodes cross.
use pulldown_cmark::{
    Alignment, CodeBlockKind, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd,
};
use scraper::{ElementRef, Html, Selector};
#[derive(Clone)]
pub(super) enum HtmlEvent {
    BlockedImage(String),
    Baseline(f32),
    Monospace(bool),
    Token(Event<'static>),
    Details {
        summary: String,
        events: Vec<HtmlEvent>,
        open: bool,
    },
}
fn emit(out: &mut Vec<HtmlEvent>, e: Event<'static>) {
    out.push(HtmlEvent::Token(e));
}
fn start(out: &mut Vec<HtmlEvent>, tag: Tag<'static>) {
    emit(out, Event::Start(tag));
}
fn end(out: &mut Vec<HtmlEvent>, tag: TagEnd) {
    emit(out, Event::End(tag));
}
fn text(out: &mut Vec<HtmlEvent>, value: impl Into<String>) {
    emit(out, Event::Text(value.into().into()));
}
fn children(el: ElementRef<'_>, out: &mut Vec<HtmlEvent>) {
    for node in el.children() {
        if let Some(child) = ElementRef::wrap(node) {
            walk(child, out)
        } else if let Some(t) = node.value().as_text() {
            let value = t.to_string();
            if value.trim().is_empty()
                && matches!(
                    el.value().name(),
                    "html"
                        | "body"
                        | "div"
                        | "section"
                        | "ul"
                        | "ol"
                        | "table"
                        | "thead"
                        | "tbody"
                        | "tr"
                )
            {
                continue;
            }
            for (i, part) in value.split('\n').enumerate() {
                if i > 0 {
                    emit(out, Event::SoftBreak);
                }
                if !part.is_empty() {
                    text(out, part);
                }
            }
        }
    }
}
fn walk(el: ElementRef<'_>, out: &mut Vec<HtmlEvent>) {
    let name = el.value().name();
    if name == "script"
        || el.value().attr("class").is_some_and(|s| {
            s.split_whitespace()
                .any(|c| matches!(c, "footnote-definition" | "footnote-definition-label"))
        })
    {
        return;
    }
    if matches!(name, "sup" | "sub") {
        let offset = if name == "sup" { -7. } else { 3.5 };
        out.push(HtmlEvent::Baseline(offset));
        children(el, out);
        out.push(HtmlEvent::Baseline(-offset));
        return;
    }
    if name == "kbd" || name == "samp" {
        out.push(HtmlEvent::Monospace(true));
        children(el, out);
        out.push(HtmlEvent::Monospace(false));
        return;
    }
    let tag = match name {
        "p" => Some(Tag::Paragraph),
        "blockquote" => Some(Tag::BlockQuote(None)),
        "strong" | "b" => Some(Tag::Strong),
        "em" | "i" => Some(Tag::Emphasis),
        "del" | "s" | "strike" => Some(Tag::Strikethrough),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Some(Tag::Heading {
            level: match name {
                "h1" => HeadingLevel::H1,
                "h2" => HeadingLevel::H2,
                "h3" => HeadingLevel::H3,
                "h4" => HeadingLevel::H4,
                "h5" => HeadingLevel::H5,
                _ => HeadingLevel::H6,
            },
            id: None,
            classes: vec![],
            attrs: vec![],
        }),
        "ul" => Some(Tag::List(None)),
        "ol" => Some(Tag::List(Some(
            el.value()
                .attr("start")
                .and_then(|s| s.parse().ok())
                .unwrap_or(1),
        ))),
        "li" => Some(Tag::Item),
        "a" => {
            let url = el.value().attr("href").unwrap_or("");
            if url.to_ascii_lowercase().starts_with("javascript:")
                || url.to_ascii_lowercase().starts_with("vbscript:")
            {
                None
            } else {
                Some(Tag::Link {
                    link_type: LinkType::Inline,
                    dest_url: url.to_owned().into(),
                    title: el.value().attr("title").unwrap_or("").to_owned().into(),
                    id: "".into(),
                })
            }
        }
        "table" => {
            let rows = Selector::parse("thead th, tr:first-child th, tr:first-child td").unwrap();
            let alignment = el
                .select(&rows)
                .map(|c| {
                    let a = c.value().attr("align").unwrap_or("");
                    let style = c.value().attr("style").unwrap_or("");
                    if a == "center" || style.contains("text-align: center") {
                        Alignment::Center
                    } else if a == "right" || style.contains("text-align: right") {
                        Alignment::Right
                    } else if a == "left" || style.contains("text-align: left") {
                        Alignment::Left
                    } else {
                        Alignment::None
                    }
                })
                .collect();
            Some(Tag::Table(alignment))
        }
        "tr" => Some(
            if el
                .parent()
                .and_then(ElementRef::wrap)
                .is_some_and(|p| p.value().name() == "thead")
            {
                Tag::TableHead
            } else {
                Tag::TableRow
            },
        ),
        "td" | "th" => Some(Tag::TableCell),
        "br" => {
            emit(out, Event::HardBreak);
            return;
        }
        "hr" => {
            emit(out, Event::Rule);
            return;
        }
        "input" => {
            if el.value().attr("type") == Some("checkbox") {
                emit(
                    out,
                    Event::TaskListMarker(el.value().attr("checked").is_some()),
                );
            }
            return;
        }
        "code" => {
            emit(out, Event::Code(el.text().collect::<String>().into()));
            return;
        }
        "pre" => {
            let child = el.children().find_map(ElementRef::wrap);
            let lang = child
                .and_then(|c| c.value().attr("class"))
                .and_then(|c| {
                    c.split_whitespace()
                        .find_map(|c| c.strip_prefix("language-"))
                })
                .unwrap_or("");
            start(
                out,
                Tag::CodeBlock(CodeBlockKind::Fenced(lang.to_string().into())),
            );
            text(out, el.text().collect::<String>());
            end(out, TagEnd::CodeBlock);
            return;
        }
        "img" => {
            let src = el.value().attr("src").unwrap_or("");
            let alt = el.value().attr("alt").unwrap_or("");
            if !src.starts_with("https://")
                && !src.starts_with("http://")
                && !src.starts_with("data:image/")
            {
                out.push(HtmlEvent::BlockedImage(format!("[Image blocked: {alt}]")));
                return;
            }
            start(
                out,
                Tag::Image {
                    link_type: LinkType::Inline,
                    dest_url: src.to_string().into(),
                    title: el.value().attr("title").unwrap_or("").to_string().into(),
                    id: "".into(),
                },
            );
            text(out, alt);
            end(out, TagEnd::Image);
            return;
        }
        "details" => {
            let mut summary = "Details".to_owned();
            let mut events = vec![];
            for child in el.children().filter_map(ElementRef::wrap) {
                if child.value().name() == "summary" {
                    summary = child.text().collect()
                } else {
                    walk(child, &mut events)
                }
            }
            out.push(HtmlEvent::Details {
                summary,
                events,
                open: el.value().attr("open").is_some(),
            });
            return;
        }
        _ => None,
    };
    if let Some(tag) = tag {
        let finish = tag.to_end();
        start(out, tag);
        children(el, out);
        end(out, finish)
    } else {
        children(el, out)
    }
}
pub(super) fn from_fragment(source: &str) -> Vec<HtmlEvent> {
    let dom = Html::parse_fragment(source);
    let mut out = vec![];
    children(dom.root_element(), &mut out);
    out
}
pub(super) fn events(source: &str) -> Vec<HtmlEvent> {
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_GFM;
    let mut source_html = String::new();
    pulldown_cmark::html::push_html(&mut source_html, Parser::new_ext(source, opts));
    let dom = Html::parse_fragment(&source_html);
    let mut out = vec![];
    children(dom.root_element(), &mut out);
    let refs = Selector::parse("sup.footnote-reference a").unwrap();
    let mut order = vec![];
    let mut counts = std::collections::HashMap::<String, usize>::new();
    for node in dom.select(&refs) {
        if let Some(id) = node.value().attr("href").and_then(|v| v.strip_prefix('#')) {
            if !counts.contains_key(id) {
                order.push(id.to_string())
            }
            *counts.entry(id.to_string()).or_default() += 1;
        }
    }
    if !order.is_empty() {
        let defs = Selector::parse("div.footnote-definition").unwrap();
        start(&mut out, Tag::List(Some(1)));
        for id in order {
            if let Some(def) = dom
                .select(&defs)
                .find(|e| e.value().attr("id") == Some(&id))
            {
                start(&mut out, Tag::Item);
                let mut body = vec![];
                children(def, &mut body);
                let at = body
                    .iter()
                    .rposition(|e| matches!(e, HtmlEvent::Token(Event::End(TagEnd::Paragraph))))
                    .unwrap_or(body.len());
                let mut back = vec![];
                for i in 0..counts[&id] {
                    text(&mut back, " ");
                    start(
                        &mut back,
                        Tag::Link {
                            link_type: LinkType::Inline,
                            dest_url: format!("#fnref-{id}-{i}").into(),
                            title: "".into(),
                            id: "".into(),
                        },
                    );
                    text(&mut back, "↩");
                    if i > 0 {
                        back.push(HtmlEvent::Baseline(-7.));
                        text(&mut back, (i + 1).to_string());
                        back.push(HtmlEvent::Baseline(7.));
                    }
                    end(&mut back, TagEnd::Link);
                }
                body.splice(at..at, back);
                out.extend(body);
                end(&mut out, TagEnd::Item);
            }
        }
        end(&mut out, TagEnd::List(true));
    }
    out
}
