//! Native file code view: original TextMate grammars, dual GitHub colors and 12/20 typography.
//! Chat fenced blocks intentionally use the original plain Markdown renderer instead.
#[path = "syntax/textmate.rs"]
mod textmate;
use crate::theme::Theme;
use gpui::prelude::*;
use gpui::*;
pub use textmate::prepare;

fn code_font() -> Font {
    // CSS.getPlatformFontsForNode confirms Menlo-Regular on the actual Mac source preview.
    let mut f = font("Menlo");
    f.weight = FontWeight::NORMAL;
    f.features = FontFeatures(std::sync::Arc::new(vec![
        ("liga".into(), 0),
        ("calt".into(), 0),
    ]));
    f
}
fn run(len: usize, color: Hsla) -> TextRun {
    TextRun {
        len,
        font: code_font(),
        font_size: None,
        letter_spacing: px(0.),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
        inline_box: None,
    }
}
fn color(value: Option<&String>, fallback: Hsla) -> Hsla {
    value
        .and_then(|s| s.strip_prefix('#'))
        .and_then(|s| u32::from_str_radix(s, 16).ok())
        .map(|n| rgb(n).into())
        .unwrap_or(fallback)
}
pub fn render_code(source: &str, language: &str, theme: Theme) -> AnyElement {
    render_code_numbered(source, language, theme, false)
}
pub fn render_code_with_selection(
    source: &str,
    language: &str,
    theme: Theme,
    scope: Option<&crate::selection::Scope>,
) -> AnyElement {
    render_code_internal(source, language, theme, false, scope)
}
pub fn render_code_numbered(
    source: &str,
    language: &str,
    theme: Theme,
    numbered: bool,
) -> AnyElement {
    render_code_internal(source, language, theme, numbered, None)
}
fn render_code_internal(
    source: &str,
    language: &str,
    theme: Theme,
    numbered: bool,
    scope: Option<&crate::selection::Scope>,
) -> AnyElement {
    CodeBody {
        document: prepare(source, language),
        theme,
        numbered,
        scope: scope.cloned(),
    }
    .into_any_element()
}
type Gutters =
    std::rc::Rc<std::cell::RefCell<Vec<(Bounds<Pixels>, ShapedLine, ContentMask<Pixels>)>>>;
struct CodeBody {
    document: std::sync::Arc<textmate::Document>,
    theme: Theme,
    numbered: bool,
    scope: Option<crate::selection::Scope>,
}
impl IntoElement for CodeBody {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
fn line_runs(
    tokens: &[textmate::Run],
    theme: Theme,
    origin: Pixels,
    window: &Window,
) -> (String, Vec<TextRun>, Pixels) {
    let mut text = String::new();
    let mut runs = vec![];
    let tab_width = window
        .text_system()
        .shape_line("0000".into(), px(12.), &[run(4, theme.fg)], None)
        .width;
    for token in tokens {
        let color = color(
            token.style.get(if theme.dark {
                "--shiki-dark"
            } else {
                "--shiki-light"
            }),
            theme.fg,
        );
        let mut start = 0;
        for (offset, ch) in token.text.char_indices() {
            if ch != '\t' {
                continue;
            }
            if offset > start {
                let piece = &token.text[start..offset];
                text.push_str(piece);
                runs.push(run(piece.len(), color));
            }
            let previous = window
                .text_system()
                .shape_line(text.clone().into(), px(12.), &runs, None)
                .width;
            let target =
                tab_width * (f32::from((origin + previous) / tab_width).floor() + 1.) - origin;
            text.push('\t');
            runs.push(run(1, color));
            let natural = window
                .text_system()
                .shape_line(text.clone().into(), px(12.), &runs, None)
                .width;
            runs.last_mut().unwrap().inline_box = Some(InlineTextBox {
                baseline_offset: px(0.),
                padding_left: px(0.),
                padding_right: target - natural,
                background_height: px(0.),
                corner_radius: px(0.),
            });
            start = offset + 1;
        }
        if start < token.text.len() {
            let piece = &token.text[start..];
            text.push_str(piece);
            runs.push(run(piece.len(), color));
        }
    }
    let width = window
        .text_system()
        .shape_line(text.clone().into(), px(12.), &runs, None)
        .width;
    (text, runs, width)
}
impl Element for CodeBody {
    type RequestLayoutState = (AnyElement, Gutters);
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, (AnyElement, Gutters)) {
        let gutters = Gutters::default();
        let digits = self.document.lines.len().to_string().len().max(2);
        let zeros: SharedString = "0".repeat(digits).into();
        let gutter = if self.numbered {
            window
                .text_system()
                .shape_line(
                    zeros.clone(),
                    px(12.),
                    &[run(zeros.len(), self.theme.subtle)],
                    None,
                )
                .width
                + px(28.)
        } else {
            px(12.)
        };
        let lines = self
            .document
            .lines
            .iter()
            .map(|line| line_runs(line, self.theme, gutter, window))
            .collect::<Vec<_>>();
        let width = lines.iter().map(|(_, _, w)| *w).fold(px(0.), Pixels::max) + gutter + px(16.);
        let mut body = div()
            .flex()
            .flex_col()
            .w(width.ceil())
            .min_w_full()
            .flex_shrink_0()
            .font_family("Menlo")
            .font_weight(FontWeight::NORMAL)
            .text_size(px(12.))
            .line_height(px(20.))
            .pt(px(10.))
            .pb(px(16.));
        for (index, (text, runs, width)) in lines.into_iter().enumerate() {
            let mut row = div()
                .flex()
                .flex_shrink_0()
                .w_full()
                .h(px(20.))
                .pr(px(16.))
                .whitespace_nowrap();
            if self.numbered {
                row = row.child(Gutter {
                    number: index + 1,
                    digits,
                    theme: self.theme,
                    gutters: gutters.clone(),
                });
            } else {
                row = row.pl(px(12.));
            }
            let label = if let Some(scope) = &self.scope {
                let mut scope = scope.clone();
                scope.separator = "\n";
                crate::selection::text(
                    &scope,
                    &format!("source-line-{index}"),
                    text,
                    runs,
                    self.theme.feedback.info.opacity(0.22),
                    vec![],
                )
            } else {
                StyledText::new(text).with_runs(runs).into_any_element()
            };
            body = body.child(row.child(div().w(width.ceil()).flex_shrink_0().child(label)));
        }
        let mut body = body.into_any_element();
        let id = body.request_layout(window, cx);
        (id, (body, gutters))
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        state: &mut (AnyElement, Gutters),
        window: &mut Window,
        cx: &mut App,
    ) {
        state.1.borrow_mut().clear();
        state.0.prepaint(window, cx);
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        state: &mut (AnyElement, Gutters),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        state.0.paint(window, cx);
        for (bounds, label, mask) in state.1.borrow().iter() {
            let bounds = Bounds::new(
                point(bounds.left().max(mask.bounds.left()), bounds.top()),
                bounds.size,
            );
            window.with_content_mask(Some(mask.clone()), |window| {
                window.paint_quad(fill(bounds, self.theme.bg));
                let _ = label.paint(
                    point(bounds.right() - px(14.) - label.width, bounds.top()),
                    px(20.),
                    window,
                    cx,
                );
            });
        }
    }
}
struct Gutter {
    number: usize,
    digits: usize,
    theme: Theme,
    gutters: Gutters,
}
impl IntoElement for Gutter {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for Gutter {
    type RequestLayoutState = ShapedLine;
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ShapedLine) {
        let zeros: SharedString = "0".repeat(self.digits).into();
        let zero = window.text_system().shape_line(
            zeros.clone(),
            px(12.),
            &[run(zeros.len(), self.theme.subtle)],
            None,
        );
        let text: SharedString = self.number.to_string().into();
        let label = window.text_system().shape_line(
            text.clone(),
            px(12.),
            &[run(text.len(), self.theme.subtle)],
            None,
        );
        let mut style = Style::default();
        style.size.width = (zero.width + px(28.)).into();
        style.size.height = px(20.).into();
        style.flex_shrink = 0.;
        (window.request_layout(style, [], cx), label)
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        label: &mut ShapedLine,
        window: &mut Window,
        _: &mut App,
    ) {
        self.gutters
            .borrow_mut()
            .push((bounds, label.clone(), window.content_mask()));
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut ShapedLine,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

#[cfg(debug_assertions)]
pub fn layout_snapshot(
    source: &str,
    language: &str,
    theme: Theme,
    window: &Window,
) -> serde_json::Value {
    let document = prepare(source, language);
    let digits = document.lines.len().to_string().len().max(2);
    let zero: SharedString = "0".repeat(digits).into();
    let gutter = window
        .text_system()
        .shape_line(
            zero.clone(),
            px(12.),
            &[run(zero.len(), theme.subtle)],
            None,
        )
        .width
        + px(28.);
    serde_json::json!({"gutter":f32::from(gutter),"lines":document.lines.iter().map(|line|{
        let (text,runs,width)=line_runs(line,theme,gutter,window);
        let shaped=window.text_system().shape_line(text.clone().into(),px(12.),&runs,None);
        serde_json::json!({"text":text,"width":f32::from(width),"positions":text.char_indices().map(|(i,c)|serde_json::json!({"character":c.to_string(),"x":f32::from(gutter+shaped.x_for_index(i))})).collect::<Vec<_>>()})
    }).collect::<Vec<_>>()})
}
