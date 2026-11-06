//! Native source-code runs. Original Shiki GitHub palette; native TextMate-like grammars.
//! Grammar coverage differs from Shiki; unsupported languages retain exact plain source.
use crate::theme::Theme;
use gpui::prelude::*;
use gpui::*;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, OnceLock},
};
use syntect::{
    easy::HighlightLines,
    highlighting::{FontStyle, Style, ThemeSet},
    parsing::SyntaxSet,
    util::LinesWithEndings,
};
type Lines = Arc<Vec<Vec<(Style, String)>>>;
fn sets() -> &'static (
    SyntaxSet,
    syntect::highlighting::Theme,
    syntect::highlighting::Theme,
) {
    static S: OnceLock<(
        SyntaxSet,
        syntect::highlighting::Theme,
        syntect::highlighting::Theme,
    )> = OnceLock::new();
    S.get_or_init(|| {
        (
            SyntaxSet::load_defaults_newlines(),
            ThemeSet::load_from_reader(&mut std::io::Cursor::new(include_bytes!(
                "assets/github-light.tmTheme"
            )))
            .unwrap(),
            ThemeSet::load_from_reader(&mut std::io::Cursor::new(include_bytes!(
                "assets/github-dark.tmTheme"
            )))
            .unwrap(),
        )
    })
}
fn lines(source: &str, language: &str, dark: bool) -> Lines {
    static CACHE: OnceLock<Mutex<VecDeque<(String, String, bool, Lines)>>> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(|| Mutex::new(VecDeque::new()))
        .lock()
        .unwrap();
    if let Some((_, _, _, lines)) = cache
        .iter()
        .find(|(s, l, d, _)| s == source && l == language && *d == dark)
    {
        return lines.clone();
    }
    let (set, light, dark_theme) = sets();
    let theme = if dark { dark_theme } else { light };
    let syntax = set
        .find_syntax_by_token(match language {
            "javascript" => "js",
            "typescript" => "ts",
            "shellscript" => "sh",
            "markdown" => "md",
            "csharp" => "cs",
            "python" => "py",
            "rust" => "rs",
            s => s,
        })
        .unwrap_or_else(|| set.find_syntax_plain_text());
    let mut h = HighlightLines::new(syntax, theme);
    let plain = Style {
        foreground: theme
            .settings
            .foreground
            .unwrap_or(syntect::highlighting::Color::BLACK),
        background: theme
            .settings
            .background
            .unwrap_or(syntect::highlighting::Color::WHITE),
        font_style: FontStyle::empty(),
    };
    let highlight =
        source.encode_utf16().count() <= 400_000 && source.split('\n').count() <= 12_000;
    let mut result = vec![];
    let display = source.strip_suffix('\n').unwrap_or(source);
    for line in LinesWithEndings::from(display) {
        let run = if highlight {
            h.highlight_line(line, set).ok()
        } else {
            None
        };
        result.push(
            run.map(|a| a.into_iter().map(|(s, t)| (s, t.to_owned())).collect())
                .unwrap_or_else(|| vec![(plain, line.into())]),
        );
    }
    if result.is_empty() {
        result.push(vec![(plain, String::new())]);
    }
    let result = Arc::new(result);
    cache.push_back((source.into(), language.into(), dark, result.clone()));
    while cache.len() > 24 {
        cache.pop_front();
    }
    result
}
pub fn render_code(source: &str, language: &str, theme: Theme) -> Div {
    render_code_numbered(source, language, theme, false)
}
pub fn render_code_with_selection(
    source: &str,
    language: &str,
    theme: Theme,
    scope: Option<&crate::selection::Scope>,
) -> Div {
    render_code_internal(source, language, theme, false, scope)
}
pub fn render_code_numbered(source: &str, language: &str, theme: Theme, numbered: bool) -> Div {
    render_code_internal(source, language, theme, numbered, None)
}
fn render_code_internal(
    source: &str,
    language: &str,
    theme: Theme,
    numbered: bool,
    scope: Option<&crate::selection::Scope>,
) -> Div {
    let lines = lines(source, language, theme.dark);
    let gutter = (lines.len().to_string().len().max(2) as f32 * 7.8) + 24.;
    let mut body = div()
        .flex()
        .flex_col()
        .font_family("Menlo")
        .text_size(px(12.))
        .line_height(px(22.))
        .py_3();
    for (index, line) in lines.iter().enumerate() {
        let mut text = String::new();
        let mut runs = vec![];
        for (style, s) in line {
            let s = s.strip_suffix('\n').unwrap_or(s);
            text.push_str(s);
            let mut font = font("Menlo");
            if style.font_style.contains(FontStyle::BOLD) {
                font.weight = FontWeight::BOLD
            }
            if style.font_style.contains(FontStyle::ITALIC) {
                font.style = gpui::FontStyle::Italic
            }
            runs.push(TextRun {
                letter_spacing: px(0.),
                len: s.len(),
                font,
                color: rgba(
                    ((style.foreground.r as u32) << 24)
                        | ((style.foreground.g as u32) << 16)
                        | ((style.foreground.b as u32) << 8)
                        | 255,
                )
                .into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
        let mut row = div().flex().min_h(px(22.)).whitespace_nowrap();
        if numbered {
            row = row.child(
                div()
                    .w(px(gutter))
                    .flex_shrink_0()
                    .pr_4()
                    .text_right()
                    .text_color(theme.subtle)
                    .child((index + 1).to_string()),
            );
        } else {
            row = row.pl_3();
        }
        let label = if let Some(scope) = scope {
            let mut scope = scope.clone();
            scope.separator = "\n";
            crate::selection::text(
                &scope,
                &format!("source-line-{index}"),
                text,
                runs,
                theme.feedback.info.opacity(0.22),
                vec![],
            )
        } else {
            StyledText::new(text).with_runs(runs).into_any_element()
        };
        body = body.child(row.child(label));
    }
    body
}
