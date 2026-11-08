//! GPUI terminal grid backed by a real PTY and VT parser. Never uses a webview.
use crate::theme::Theme;
use backchat_core::terminal::{Color, Terminal};
use gpui::{prelude::*, *};
use std::{ops::Range, path::Path, time::Duration};
actions!(native_terminal, [CopySelection, Paste, SelectAll]);
pub struct TerminalView {
    pub focus: FocusHandle,
    terminal: Terminal,
    theme: Theme,
    bounds: Bounds<Pixels>,
    selection: Option<(usize, usize)>,
    selecting: bool,
    marked: String,
    error: Option<String>,
}
impl TerminalView {
    pub fn new(cwd: &Path, theme: Theme, cx: &mut Context<Self>) -> anyhow::Result<Self> {
        let terminal = Terminal::spawn(cwd, 100, 14)?;
        Ok(Self::from_terminal(terminal, theme, cx))
    }
    pub fn from_terminal(terminal: Terminal, theme: Theme, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                if weak
                    .update(cx, |s, cx| {
                        if s.terminal.drain() {
                            cx.notify()
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            focus: cx.focus_handle(),
            terminal,
            theme,
            bounds: Bounds::default(),
            selection: None,
            selecting: false,
            marked: String::new(),
            error: None,
        }
    }
    pub fn output_snapshot(&self) -> serde_json::Value {
        self.terminal.output_snapshot()
    }
    pub fn id(&self) -> String {
        self.terminal.id.clone()
    }
    pub fn is_alive(&self) -> bool {
        self.terminal.exit_code().is_none()
    }
    pub fn cancel(&mut self, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let result = self.terminal.kill();
        cx.notify();
        result
    }
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify()
    }
    pub fn title(&self) -> String {
        let t = self.terminal.title();
        if t.is_empty() { "Terminal".into() } else { t }
    }
    fn send(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        if let Err(e) = self.terminal.write(bytes) {
            self.error = Some(e.to_string())
        }
        cx.notify()
    }
    fn index_at(&self, p: Point<Pixels>) -> usize {
        let (rows, cols) = self.terminal.size();
        let col = (f32::from(p.x - self.bounds.left()) / 7.8).max(0.) as usize;
        let row = (f32::from(p.y - self.bounds.top()) / 18.).max(0.) as usize;
        row.min(rows.saturating_sub(1) as usize) * cols as usize
            + col.min(cols.saturating_sub(1) as usize)
    }
    fn selected_text(&self) -> String {
        let Some((a, b)) = self.selection else {
            return String::new();
        };
        let start = a.min(b);
        let end = a.max(b);
        let (_, cols) = self.terminal.size();
        let mut out = String::new();
        for (r, row) in self.terminal.cells().iter().enumerate() {
            for (c, cell) in row.iter().enumerate() {
                let i = r * cols as usize + c;
                if i >= start && i <= end && !cell.continuation {
                    out.push_str(if cell.text.is_empty() {
                        " "
                    } else {
                        &cell.text
                    })
                }
            }
            if r * cols as usize + cols as usize - 1 >= start && (r + 1) * cols as usize <= end {
                out = out.trim_end().to_owned();
                out.push('\n')
            }
        }
        out.trim_end().into()
    }
    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = k.modifiers;
        if m.platform {
            return;
        }
        let seq = match k.key.as_str() {
            "enter" => Some("\r"),
            "backspace" => Some("\x7f"),
            "delete" => Some("\x1b[3~"),
            "escape" => Some("\x1b"),
            "tab" => Some(if m.shift { "\x1b[Z" } else { "\t" }),
            "up" => Some("\x1b[A"),
            "down" => Some("\x1b[B"),
            "right" => Some("\x1b[C"),
            "left" => Some("\x1b[D"),
            "home" => Some("\x1b[H"),
            "end" => Some("\x1b[F"),
            "pageup" => Some("\x1b[5~"),
            "pagedown" => Some("\x1b[6~"),
            "f1" => Some("\x1bOP"),
            "f2" => Some("\x1bOQ"),
            "f3" => Some("\x1bOR"),
            "f4" => Some("\x1bOS"),
            _ => None,
        };
        if let Some(s) = seq {
            self.send(s.as_bytes(), cx);
            cx.stop_propagation();
            return;
        }
        if m.control {
            let key = k.key.as_bytes();
            if key.len() == 1 {
                let c = key[0].to_ascii_uppercase();
                if (b'@'..=b'_').contains(&c) {
                    self.send(&[c & 31], cx);
                    cx.stop_propagation();
                    return;
                }
            }
            if k.key == "space" {
                self.send(&[0], cx);
                cx.stop_propagation()
            }
        } else if m.alt {
            if let Some(c) = &k.key_char {
                self.send(format!("\x1b{c}").as_bytes(), cx);
                cx.stop_propagation()
            }
        }
    }
}
impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        *actual = Some(0..self.marked.encode_utf16().count());
        Some(self.marked.clone())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let n = self.marked.encode_utf16().count();
        Some(UTF16Selection {
            range: n..n,
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then_some(0..self.marked.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked.clear()
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked.clear();
        self.send(text.as_bytes(), cx)
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = text.into();
        cx.notify()
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        b: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (r, c) = self.terminal.cursor();
        Some(Bounds::new(
            b.origin + point(px(c as f32 * 7.8), px(r as f32 * 18.)),
            size(px(7.8), px(18.)),
        ))
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(0)
    }
}
impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("terminal-view")
            .key_context("NativeTerminal")
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .bg(self.theme.bg)
            .text_color(self.theme.fg)
            .font_family("JetBrains Mono")
            .text_size(px(13.))
            .on_action(cx.listener(|s, _: &CopySelection, _, cx| {
                let text = s.selected_text();
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text))
                }
            }))
            .on_action(cx.listener(|s, _: &Paste, _, cx| {
                if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    s.send(t.as_bytes(), cx)
                }
            }))
            .on_action(cx.listener(|s, _: &SelectAll, _, cx| {
                let (r, c) = s.terminal.size();
                s.selection = Some((0, (r as usize * c as usize).saturating_sub(1)));
                cx.notify()
            }))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, w, cx| {
                    w.focus(&s.focus);
                    let i = s.index_at(e.position);
                    s.selection = Some((i, i));
                    s.selecting = true;
                    cx.notify()
                }),
            )
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                if s.selecting {
                    let i = s.index_at(e.position);
                    if let Some((a, _)) = s.selection {
                        s.selection = Some((a, i));
                        cx.notify()
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, _| s.selecting = false),
            )
            .on_scroll_wheel(cx.listener(|s, e: &ScrollWheelEvent, _, cx| {
                let dy = f32::from(e.delta.pixel_delta(px(18.)).y);
                s.terminal.scroll((dy / 18.) as i32);
                cx.notify()
            }))
            .child(TerminalElement { view: cx.entity() })
    }
}
struct TerminalElement {
    view: Entity<TerminalView>,
}
impl IntoElement for TerminalElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for TerminalElement {
    type RequestLayoutState = ();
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
        w: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut s = Style::default();
        s.size = Size {
            width: relative(1.).into(),
            height: relative(1.).into(),
        };
        (w.request_layout(s, [], cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        b: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        cx: &mut App,
    ) {
        self.view.update(cx, |s, _| {
            s.bounds = b;
            let cols = (f32::from(b.size.width) / 7.8).floor().max(1.) as u16;
            let rows = (f32::from(b.size.height) / 18.).floor().max(1.) as u16;
            let _ = s.terminal.resize(cols, rows);
        });
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        b: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) {
        let s = self.view.read(cx);
        w.handle_input(&s.focus, ElementInputHandler::new(b, self.view.clone()), cx);
        let cells = s.terminal.cells();
        let (_, cols) = s.terminal.size();
        let cursor = s.terminal.cursor();
        let focus = s.focus.is_focused(w);
        let t = s.theme;
        let selection = s.selection;
        w.with_content_mask(Some(ContentMask { bounds: b }), |w| {
            for (r, row) in cells.iter().enumerate() {
                for (c, cell) in row.iter().enumerate() {
                    if cell.continuation {
                        continue;
                    }
                    let index = r * cols as usize + c;
                    let selected =
                        selection.is_some_and(|(a, z)| index >= a.min(z) && index <= a.max(z));
                    let cursor_here = focus && cursor == (r as u16, c as u16);
                    let mut fg = color(cell.fg, t.fg);
                    let mut bg = color(cell.bg, t.bg);
                    if cell.inverse {
                        std::mem::swap(&mut fg, &mut bg)
                    }
                    if selected || cursor_here {
                        std::mem::swap(&mut fg, &mut bg)
                    }
                    let bounds = Bounds::new(
                        b.origin + point(px(c as f32 * 7.8), px(r as f32 * 18.)),
                        size(px(if cell.wide { 15.6 } else { 7.8 }), px(18.)),
                    );
                    if bg != t.bg {
                        w.paint_quad(fill(bounds, bg))
                    }
                    if !cell.text.is_empty() {
                        let mut f = font("JetBrains Mono");
                        if cell.bold {
                            f.weight = FontWeight::BOLD
                        }
                        if cell.italic {
                            f.style = FontStyle::Italic
                        }
                        let run = TextRun { inline_box: None, font_size: None,
                            letter_spacing: px(0.),
                            len: cell.text.len(),
                            font: f,
                            color: fg,
                            background_color: None,
                            underline: cell.underline.then_some(UnderlineStyle {
                                thickness: px(1.),
                                color: Some(fg),
                                wavy: false,
                            }),
                            strikethrough: None,
                        };
                        let line = w.text_system().shape_line(
                            cell.text.clone().into(),
                            px(13.),
                            &[run],
                            None,
                        );
                        let _ = line.paint(bounds.origin, px(18.), w, cx);
                    }
                }
            }
        });
    }
}
fn color(c: Color, default: Hsla) -> Hsla {
    match c {
        Color::Default => default,
        Color::Rgb(r, g, b) => rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32).into(),
        Color::Indexed(i) => {
            let palette = [
                0x000000, 0xcd0000, 0x00cd00, 0xcdcd00, 0x0000ee, 0xcd00cd, 0x00cdcd, 0xe5e5e5,
                0x7f7f7f, 0xff0000, 0x00ff00, 0xffff00, 0x5c5cff, 0xff00ff, 0x00ffff, 0xffffff,
            ];
            if i < 16 {
                rgb(palette[i as usize]).into()
            } else if i >= 232 {
                let x = 8 + (i as u32 - 232) * 10;
                rgb(x * 0x010101).into()
            } else {
                let n = i as u32 - 16;
                let scale = |v| if v == 0 { 0 } else { 55 + 40 * v };
                rgb((scale(n / 36) << 16) | (scale(n / 6 % 6) << 8) | scale(n % 6)).into()
            }
        }
    }
}
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-c", CopySelection, Some("NativeTerminal")),
        KeyBinding::new("cmd-v", Paste, Some("NativeTerminal")),
        KeyBinding::new("cmd-a", SelectAll, Some("NativeTerminal")),
    ]);
}
