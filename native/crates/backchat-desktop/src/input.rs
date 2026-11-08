//! Native multiline input. Adapted from GPUI 0.2.2's Apache-2.0 input example.
//! UTF-16 platform ranges are converted to UTF-8; grapheme deletion preserves CJK/emoji.
use gpui::prelude::*;
use gpui::*;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
mod edit_history;
use edit_history::{EditHistory,EditKind};

actions!(
    input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        MenuHome,
        MenuEnd,
        Paste,
        Cut,
        Copy,
        Undo,
        Redo,
        Newline,
        Submit,
        ForceSubmit,
        Queue,
        Escape,
        Complete
    ]
);

#[derive(Clone)]
pub enum InputEvent {
    Changed(String),
    Submit { queue: bool },
    Escape,
    Navigate(isize),
    NavigateEdge(bool),
    Complete,
    EmptyBackspace,
}

#[derive(Clone)]
struct Snapshot {
    text: SharedString,
    selection: Range<usize>,
    reversed: bool,
}

pub struct TextInput {
    pub focus: FocusHandle,
    pub content: SharedString,
    pub placeholder: SharedString,
    pub accessible_role:Option<accesskit::Role>,
    pub accessible_label:Option<SharedString>,
    pub accessible_expanded:Option<bool>,
    pub multiline: bool,
    pub enter_inserts_newline: bool,
    pub completion_active: bool,
    pub menu_navigation: bool,
    pub tab_completion: bool,
    pub masked: bool,
    pub disabled: bool,
    pub min_height: f32,
    /// Center text within a single-line input while retaining its full hit area.
    pub center_single_line: bool,
    pub padding_inline: f32,
    pub max_height: f32,
    pub line_height: f32,
    pub foreground: Hsla,
    pub hint: Hsla,
    pub font_size: f32,
    selected: Range<usize>,
    reversed: bool,
    marked: Option<Range<usize>>,
    selecting: bool,
    layout: Vec<(usize, Pixels, WrappedLine)>,
    bounds: Option<Bounds<Pixels>>,
    height: f32,
    scroll_y: Pixels,
    scroll_x: Pixels,
    history: EditHistory,
    focus_observers: Vec<Subscription>,
    last_logical_focus: bool,
}
impl EventEmitter<InputEvent> for TextInput {}
impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl TextInput {
    pub fn new(
        placeholder: impl Into<SharedString>,
        multiline: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            content: "".into(),
            placeholder: placeholder.into(),
            accessible_role:None,
            accessible_label:None,
            accessible_expanded:None,
            multiline,
            enter_inserts_newline: false,
            completion_active: false,
            menu_navigation: false,
            tab_completion: false,
            masked: false,
            disabled: false,
            min_height: if multiline { 48. } else { 28. },
            center_single_line: false,
            padding_inline: 0.,
            max_height: 220.,
            line_height: 22.,
            foreground: rgb(0x141414).into(),
            hint: rgb(0x5c5c5c).into(),
            font_size: 14.,
            selected: 0..0,
            reversed: false,
            marked: None,
            selecting: false,
            layout: vec![],
            bounds: None,
            height: if multiline { 48. } else { 28. },
            scroll_y: px(0.),
            scroll_x: px(0.),
            history: EditHistory::default(),
            focus_observers: vec![],
            last_logical_focus: false,
        }
    }
    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.content = text.into();
        self.scroll_x=px(0.);
        let n = self.content.len();
        self.selected = n..n;
        self.marked = None;
        self.history.clear();
        self.last_logical_focus=false;
        self.reversed=false;
        cx.notify();
    }
    pub fn select_bytes(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let range=normalized_range(&self.content, range);
        if self.selected!=range || self.reversed {self.history.close();}
        self.selected = range;
        self.reversed = false;
        cx.notify();
    }
    pub(crate) fn geometry_for_testing(&self)->serde_json::Value {
        let caret=self.position(self.cursor());
        let caret_x=if self.multiline{caret.x-self.scroll_x}else{(caret.x-self.scroll_x).clamp(px(0.),self.bounds.map(|b|(b.size.width-px(1.)).max(px(0.))).unwrap_or(px(0.)))};
        serde_json::json!({"text":self.text(),"multiline":self.multiline,"paddingInline":self.padding_inline,"bounds":self.bounds.map(crate::accessibility::rect),"scrollX":f32::from(self.scroll_x),"scrollY":f32::from(self.scroll_y),"selectionBytes":[self.selected.start,self.selected.end],"selectionReversed":self.reversed,"caretX":f32::from(caret_x),"lines":self.layout.iter().map(|(start,y,line)|serde_json::json!({"start":start,"y":f32::from(*y),"width":f32::from(line.size(px(self.line_height)).width),"height":f32::from(line.size(px(self.line_height)).height)})).collect::<Vec<_>>()})
    }
    pub fn text(&self) -> String {
        self.content.to_string()
    }
    pub fn cursor(&self) -> usize {
        if self.reversed {
            self.selected.start
        } else {
            self.selected.end
        }
    }
    fn move_to(&mut self, n: usize, cx: &mut Context<Self>) {
        let n = byte_boundary(&self.content, n);
        if self.selected!=(n..n) {self.history.close();}
        self.selected = n..n;
        self.reversed = false;
        cx.notify();
    }
    fn select_to(&mut self, n: usize, cx: &mut Context<Self>) {
        let n = byte_boundary(&self.content, n);
        if n!=self.cursor() {self.history.close();}
        if self.reversed {
            self.selected.start = n
        } else {
            self.selected.end = n
        }
        if self.selected.start > self.selected.end {
            self.selected = self.selected.end..self.selected.start;
            self.reversed = !self.reversed;
        }
        cx.notify();
    }
    fn prev(&self, n: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(i, _)| (i < n).then_some(i))
            .unwrap_or(0)
    }
    fn next(&self, n: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(i, _)| (i > n).then_some(i))
            .unwrap_or(self.content.len())
    }
    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(
            if self.selected.is_empty() {
                self.prev(self.cursor())
            } else {
                self.selected.start
            },
            cx,
        )
    }
    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(
            if self.selected.is_empty() {
                self.next(self.cursor())
            } else {
                self.selected.end
            },
            cx,
        )
    }
    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.prev(self.cursor()), cx)
    }
    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next(self.cursor()), cx)
    }
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected!=(0..self.content.len()) {self.history.close();}
        self.reversed=false;
        self.selected = 0..self.content.len();
        cx.notify()
    }
    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx)
    }
    fn menu_home(&mut self, _: &MenuHome, w: &mut Window, cx: &mut Context<Self>) {
        if self.menu_navigation { cx.emit(InputEvent::NavigateEdge(false)); } else { self.home(&Home, w, cx); }
    }
    fn menu_end(&mut self, _: &MenuEnd, w: &mut Window, cx: &mut Context<Self>) {
        if self.menu_navigation { cx.emit(InputEvent::NavigateEdge(true)); } else { self.end(&End, w, cx); }
    }
    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), cx)
    }
    fn vertical(&mut self, delta: f32, cx: &mut Context<Self>) {
        if let Some(b) = self.bounds {
            let p = self.position(self.cursor());
            let n = self.index_at(
                b.origin + point(p.x-self.scroll_x, p.y + px(delta * self.line_height) - self.scroll_y),
            );
            self.move_to(n, cx)
        }
    }
    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.completion_active {
            cx.emit(InputEvent::Navigate(-1))
        } else {
            self.vertical(-1., cx)
        }
    }
    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if self.completion_active {
            cx.emit(InputEvent::Navigate(1))
        } else {
            self.vertical(1., cx)
        }
    }
    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {return;}
        if self.content.is_empty() {
            self.history.close();
            cx.emit(InputEvent::EmptyBackspace);
            return;
        }
        let range=if self.selected.is_empty(){self.prev(self.cursor())..self.cursor()}else{self.selected.clone()};
        self.replace_content(range,"",EditKind::Backward,cx);
    }
    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {return;}
        let range=if self.selected.is_empty(){self.cursor()..self.next(self.cursor())}else{self.selected.clone()};
        self.replace_content(range,"",EditKind::Forward,cx);
    }
    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.replace_content(self.marked.clone().unwrap_or(self.selected.clone()),&s,EditKind::Atomic,cx);
        } else { cx.propagate(); }
    }
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected.clone()].into(),
            ))
        }
    }
    fn cut(&mut self, _: &Cut, w: &mut Window, cx: &mut Context<Self>) {
        if !self.selected.is_empty() {
            self.copy(&Copy, w, cx);
            self.replace_content(self.selected.clone(), "", EditKind::Atomic, cx)
        }
    }
    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        if let Some(s) = self.history.undo() { self.restore(s,cx); }
    }
    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        if let Some(s) = self.history.redo() { self.restore(s,cx); }
    }
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.content.clone(),
            selection: self.selected.clone(),
            reversed: self.reversed,
        }
    }
    fn restore(&mut self, s: Snapshot, cx: &mut Context<Self>) {
        self.content = s.text;
        self.selected = s.selection;
        self.reversed = s.reversed;
        self.marked = None;
        cx.emit(InputEvent::Changed(self.text()));
        cx.notify()
    }
    fn replace_content(&mut self, r:Range<usize>, s:&str, kind:EditKind, cx:&mut Context<Self>) {
        if self.disabled {return;}
        let r = normalized_range(&self.content, r);
        if r.is_empty() && s.is_empty() {return;}
        let before=self.snapshot();
        let s = if self.multiline {
            s.to_owned()
        } else {
            s.replace(['\n', '\r'], " ")
        };
        self.content = format!(
            "{}{}{}",
            &self.content[..r.start],
            s,
            &self.content[r.end..]
        )
        .into();
        let n = r.start + s.len();
        self.selected = n..n;
        self.marked = None;
        self.reversed=false;
        self.history.record(before,self.snapshot(),kind,r);
        cx.emit(InputEvent::Changed(self.text()));
        cx.notify();
    }
    fn newline(&mut self, _: &Newline, w: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            self.replace_text_in_range(None, "\n", w, cx)
        }
    }
    fn submit(&mut self, _: &Submit, w: &mut Window, cx: &mut Context<Self>) {
        if !self.disabled && self.marked.is_none() {
            if self.enter_inserts_newline && self.multiline {
                self.replace_text_in_range(None, "\n", w, cx)
            } else {
                cx.emit(InputEvent::Submit { queue: false })
            }
        }
    }
    fn force_submit(&mut self, _: &ForceSubmit, _: &mut Window, cx: &mut Context<Self>) {
        if !self.disabled && self.marked.is_none() {
            cx.emit(InputEvent::Submit { queue: false })
        }
    }
    fn queue(&mut self, _: &Queue, _: &mut Window, cx: &mut Context<Self>) {
        if !self.disabled && self.marked.is_none() {
            cx.emit(InputEvent::Submit { queue: true })
        }
    }
    fn complete(&mut self, _: &Complete, _: &mut Window, cx: &mut Context<Self>) {
        if !self.disabled && self.marked.is_none() && self.tab_completion {
            cx.emit(InputEvent::Complete)
        } else {
            cx.propagate();
        }
    }
    fn escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(InputEvent::Escape)
    }
    fn utf8(&self, n: usize) -> usize {
        utf16_to_utf8(&self.content, n)
    }
    fn utf16(&self, n: usize) -> usize {
        self.content[..byte_boundary(&self.content, n)]
            .encode_utf16()
            .count()
    }
    fn from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.utf8(r.start)..self.utf8(r.end)
    }
    fn to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.utf16(r.start)..self.utf16(r.end)
    }
    fn position(&self, n: usize) -> Point<Pixels> {
        for (start, y, line) in &self.layout {
            if n <= *start + line.len() {
                return line
                    .position_for_index(n.saturating_sub(*start), px(self.line_height))
                    .unwrap_or_default()
                    + point(px(0.), *y);
            }
        }
        point(px(0.), px(0.))
    }
    fn index_at(&self, p: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let Some(b) = self.bounds else { return 0 };
        let p = p - b.origin + point(self.scroll_x, self.scroll_y);
        for (start, y, l) in &self.layout {
            if p.y < *y + l.size(px(self.line_height)).height {
                return byte_boundary(
                    &self.content,
                    start
                        + l.closest_index_for_position(point(p.x, p.y - *y), px(self.line_height))
                            .unwrap_or_else(|i| i),
                );
            }
        }
        self.content.len()
    }
}
fn byte_boundary(s: &str, n: usize) -> usize {
    let mut n = n.min(s.len());
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    n
}
fn normalized_range(s: &str, r: Range<usize>) -> Range<usize> {
    let a = byte_boundary(s, r.start);
    let b = byte_boundary(s, r.end);
    a.min(b)..a.max(b)
}
fn utf16_to_utf8(s: &str, n: usize) -> usize {
    let (mut a, mut b) = (0, 0);
    for c in s.chars() {
        if b >= n {
            break;
        }
        a += c.len_utf8();
        b += c.len_utf16()
    }
    a
}
impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.from_utf16(&r);
        *actual = Some(self.to_utf16(&r));
        Some(self.content[r].into())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.to_utf16(&self.selected),
            reversed: self.reversed,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.to_utf16(r))
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        let r = r
            .as_ref()
            .map(|r| self.from_utf16(r))
            .or(self.marked.clone())
            .unwrap_or(self.selected.clone());
        let kind=if self.marked.is_some(){EditKind::Composition}else{EditKind::Insert};
        self.replace_content(r,s,kind,cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        let r = r
            .as_ref()
            .map(|r| self.from_utf16(r))
            .or(self.marked.clone())
            .unwrap_or(self.selected.clone());
        let r = normalized_range(&self.content, r);
        let before=self.snapshot();
        self.content = format!(
            "{}{}{}",
            &self.content[..r.start],
            s,
            &self.content[r.end..]
        )
        .into();
        self.marked = (!s.is_empty()).then_some(r.start..r.start + s.len());
        self.selected = selection
            .map(|v| r.start + utf16_to_utf8(s, v.start)..r.start + utf16_to_utf8(s, v.end))
            .unwrap_or(r.start + s.len()..r.start + s.len());
        self.reversed=false;
        self.history.record(before,self.snapshot(),EditKind::Composition,r);
        cx.emit(InputEvent::Changed(self.text()));
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        r: Range<usize>,
        b: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let r = self.from_utf16(&r);
        let p = self.position(r.start);
        Some(Bounds::new(
            b.origin + p - point(self.scroll_x, self.scroll_y),
            size(px(2.), px(self.line_height)),
        ))
    }
    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.utf16(self.index_at(p)))
    }
}
struct InputElement {
    input: Entity<TextInput>,
}
struct InputPaint {
    lines: Vec<(usize, Pixels, WrappedLine)>,
}
impl InputElement {
    fn register_accessibility(&self, bounds: Bounds<Pixels>, window: &Window, cx: &App) {
        use accesskit::{Action as AxAction, ActionData, Node, Role, TextPosition, TextSelection};
        let input = self.input.read(cx);
        let key = format!("input-{}", self.input.entity_id().as_u64());
        let run_key = format!("{key}-text");
        let Some(run_id) = crate::accessibility::node_id(&run_key, window) else { return };
        let mut boundaries = vec![0];
        let mut lengths = vec![];
        for (start, grapheme) in input.content.grapheme_indices(true) {
            // AccessKit uses a u8 byte count. Extremely long combining
            // sequences remain lossless by splitting at UTF-8 boundaries.
            if grapheme.len() <= u8::MAX as usize {
                lengths.push(grapheme.len() as u8);
                boundaries.push(start + grapheme.len());
            } else {
                for (offset, ch) in grapheme.char_indices() {
                    lengths.push(ch.len_utf8() as u8);
                    boundaries.push(start + offset + ch.len_utf8());
                }
            }
        }
        let value = if input.masked { "•".repeat(lengths.len()) } else { input.content.to_string() };
        let mut run = Node::new(Role::TextRun);
        run.set_value(value.clone());
        run.set_bounds(crate::accessibility::rect(bounds));
        run.set_character_lengths(if input.masked { vec![3; lengths.len()] } else { lengths });
        let mut node = Node::new(if input.masked { Role::PasswordInput } else {input.accessible_role.unwrap_or(if input.multiline { Role::MultilineTextInput } else { Role::TextInput })});
        if let Some(expanded)=input.accessible_expanded{node.set_expanded(expanded);}
        if input.accessible_role==Some(Role::EditableComboBox){node.set_auto_complete(accesskit::AutoComplete::List);}
        node.set_placeholder(input.placeholder.to_string());
        node.set_label(input.accessible_label.as_ref().unwrap_or(&input.placeholder).to_string());
        node.set_value(value);
        node.set_bounds(crate::accessibility::rect(bounds));
        node.set_children([run_id]);
        let start = boundaries.partition_point(|byte| *byte < input.selected.start);
        let end = boundaries.partition_point(|byte| *byte < input.selected.end);
        let (anchor, focus) = if input.reversed { (end, start) } else { (start, end) };
        node.set_text_selection(TextSelection {
            anchor: TextPosition { node: run_id, character_index: anchor },
            focus: TextPosition { node: run_id, character_index: focus },
        });
        let disabled = input.disabled;
        if disabled { node.set_disabled(); }
        else {
            for action in [AxAction::Focus, AxAction::SetValue, AxAction::ReplaceSelectedText, AxAction::SetTextSelection] { node.add_action(action); }
        }
        let focused = input.focus.is_focused(window);
        let weak = self.input.downgrade();
        let handler: crate::accessibility::Handler = std::rc::Rc::new(move |request, window, cx| {
            if disabled { return }
            let _ = weak.update(cx, |input, cx| {
                if input.disabled { return }
                match request.action {
                    AxAction::Focus => { window.focus(&input.focus); cx.notify(); }
                    AxAction::SetValue | AxAction::ReplaceSelectedText => {
                        if let Some(ActionData::Value(value)) = request.data {
                            let range = (request.action == AxAction::SetValue).then(|| 0..input.content.encode_utf16().count());
                            input.replace_text_in_range(range, &value, window, cx);
                        }
                    }
                    AxAction::SetTextSelection => {
                        if let Some(ActionData::SetTextSelection(selection)) = request.data {
                            if selection.anchor.node != run_id || selection.focus.node != run_id { return }
                            let a = boundaries.get(selection.anchor.character_index).copied().unwrap_or(input.content.len());
                            let b = boundaries.get(selection.focus.character_index).copied().unwrap_or(input.content.len());
                            input.selected = normalized_range(&input.content, a..b);
                            input.reversed = a > b;
                            window.focus(&input.focus);
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            });
        });
        crate::accessibility::register(run_key, run, false, None, window);
        crate::accessibility::register(key, node, focused, Some(handler), window);
    }
}
impl IntoElement for InputElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for InputElement {
    type RequestLayoutState = ();
    type PrepaintState = InputPaint;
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
        s.size.width = relative(1.).into();
        s.size.height = px(self.input.read(cx).height).into();
        (w.request_layout(s, [], cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        b: Bounds<Pixels>,
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) -> InputPaint {
        self.register_accessibility(b, w, cx);
        let i = self.input.read(cx);
        let b=Bounds::new(b.origin+point(px(i.padding_inline),px(0.)),size((b.size.width-px(2.*i.padding_inline)).max(px(0.)),b.size.height));
        let line_height = i.line_height;
        let empty = i.content.is_empty();
        let text = if empty {
            i.placeholder.clone()
        } else if i.masked {
            "*".repeat(i.content.len()).into()
        } else {
            i.content.clone()
        };
        let style = w.text_style();
        let base = TextRun { inline_box: None, font_size: None,
            letter_spacing: style.letter_spacing,
            len: text.len(),
            font: style.font(),
            color: if empty { i.hint } else { i.foreground },
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if let Some(r) = &i.marked {
            vec![
                TextRun { inline_box: None, font_size: None,
                    len: r.start,
                    ..base.clone()
                },
                TextRun { inline_box: None, font_size: None,
                    len: r.len(),
                    underline: Some(UnderlineStyle {
                        color: Some(i.foreground),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    ..base.clone()
                },
                TextRun { inline_box: None, font_size: None,
                    len: text.len() - r.end,
                    ..base
                },
            ]
        } else {
            vec![base]
        };
        let shaped = w
            .text_system()
            .shape_text(text, px(i.font_size), &runs, i.multiline.then_some(b.size.width), None)
            .unwrap_or_default();
        let (mut start, mut y) = (0, if !i.multiline && i.center_single_line {((b.size.height-px(line_height))/2.).max(px(0.))} else {px(0.)});
        let lines = shaped
            .into_iter()
            .map(|line| {
                let v = (start, y, line.clone());
                start += line.len() + 1;
                y += line.size(px(line_height)).height;
                v
            })
            .collect();
        self.input.update(cx, |i, cx| {
            let h = if i.multiline {
                f32::from(y).clamp(i.min_height, i.max_height)
            } else {
                i.min_height
            };
            if (i.height - h).abs() > 1. {
                i.height = h;
                cx.notify();
            }
        });
        InputPaint { lines }
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        b: Bounds<Pixels>,
        _: &mut (),
        p: &mut InputPaint,
        w: &mut Window,
        cx: &mut App,
    ) {
        let padding=self.input.read(cx).padding_inline;
        let b=Bounds::new(b.origin+point(px(padding),px(0.)),size((b.size.width-px(2.*padding)).max(px(0.)),b.size.height));
        self.input.update(cx, |i, _| {
            i.layout = p.lines.clone();
            i.bounds = Some(b);
            let cursor = i.position(i.cursor());
            if !i.multiline {
                let width=i.layout.iter().map(|(_,_,line)|line.size(px(i.line_height)).width).fold(px(0.),|a,b|a.max(b));
                if i.selected.is_empty() || i.selected.len()!=i.content.len(){
                    if cursor.x<i.scroll_x {i.scroll_x=cursor.x.floor();}
                    if cursor.x>i.scroll_x+b.size.width {i.scroll_x=(cursor.x-b.size.width).floor();}
                }
                i.scroll_x=i.scroll_x.max(px(0.)).min((width-b.size.width).floor().max(px(0.)));
            } else {i.scroll_x=px(0.);}
            if cursor.y < i.scroll_y {
                i.scroll_y = cursor.y;
            }
            if cursor.y + px(i.line_height) > i.scroll_y + b.size.height {
                i.scroll_y = cursor.y + px(i.line_height) - b.size.height;
            }
        });
        let i = self.input.read(cx);
        let focus = i.focus.clone();
        let selected = i.selected.clone();
        let cursor = i.position(i.cursor());
        let scroll = i.scroll_y;
        let scroll_x = i.scroll_x;
        let color = i.foreground;
        let disabled = i.disabled;
        let line_height = i.line_height;
        let multiline=i.multiline;
        let caret_width=if multiline {1.5}else{1.};
        if !disabled {
            w.handle_input(&focus, ElementInputHandler::new(b, self.input.clone()), cx);
        }
        w.with_content_mask(Some(ContentMask { bounds: b }), |w| {
            for (start, y, l) in &p.lines {
                if !selected.is_empty() {
                    let a = selected.start.saturating_sub(*start).min(l.len());
                    let z = selected.end.saturating_sub(*start).min(l.len());
                    if z > a {
                        let p1 = l.position_for_index(a, px(line_height)).unwrap_or_default();
                        let p2 = l.position_for_index(z, px(line_height)).unwrap_or_default();
                        let mut line_y = p1.y;
                        while line_y <= p2.y {
                            let x1 = if line_y == p1.y { p1.x } else { px(0.) };
                            let x2 = if line_y == p2.y { p2.x } else { b.size.width };
                            w.paint_quad(fill(
                                Bounds::new(
                                    b.origin + point(x1-scroll_x, *y + line_y - scroll),
                                    size((x2 - x1).max(px(2.)), px(line_height)),
                                ),
                                rgba(0xf84f3238),
                            ));
                            line_y += px(line_height);
                        }
                    }
                }
                let _ = l.paint(
                    b.origin + point(-scroll_x, *y - scroll),
                    px(line_height),
                    TextAlign::Left,
                    Some(b),
                    w,
                    cx,
                );
            }
            if !disabled && focus.is_focused(w) && selected.is_empty() {
                w.paint_quad(fill(
                    Bounds::new(
                        b.origin + point(if multiline {cursor.x-scroll_x}else{(cursor.x-scroll_x).clamp(px(0.),(b.size.width-px(caret_width)).max(px(0.)))}, cursor.y-scroll),
                        size(px(caret_width), px(line_height)),
                    ),
                    color,
                ));
            }
        });
    }
}
impl Render for TextInput {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // DOM focus changes also apply in an inactive window. GPUI's focus
        // subscriptions deliberately suppress those while the window is inactive.
        let logical_focus=self.focus.is_focused(w);
        if logical_focus!=self.last_logical_focus {
            self.history.close();
            if logical_focus && !self.multiline && w.keyboard_focus_visible() {self.selected=0..self.content.len();self.reversed=false;}
            self.last_logical_focus=logical_focus;
        }
        if self.focus_observers.is_empty() {
            self.focus_observers.push(cx.on_focus(&self.focus,w,|s,w,cx|{
                s.history.close();
                if !s.multiline && w.keyboard_focus_visible() {s.selected=0..s.content.len();s.reversed=false;cx.notify();}
            }));
            self.focus_observers.push(cx.on_blur(&self.focus,w,|s,_,_|s.history.close()));
        }
        let focus=self.focus.clone().tab_stop(!self.disabled);
        div()
            .w_full()
            .key_context("BackchatInput")
            .track_focus(&focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::menu_home))
            .on_action(cx.listener(Self::menu_end))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::force_submit))
            .on_action(cx.listener(Self::queue))
            .on_action(cx.listener(Self::escape))
            .on_action(cx.listener(Self::complete))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, w, cx| {
                    if s.disabled {
                        return;
                    }
                    w.focus(&s.focus);
                    s.selecting = true;
                    let n = s.index_at(e.position);
                    if e.click_count >= 3 {
                        s.history.close();
                        s.selected = 0..s.content.len();
                    } else if e.click_count == 2 {
                        let word = s
                            .content
                            .unicode_word_indices()
                            .find(|(i, t)| *i <= n && n <= *i + t.len())
                            .map(|(i, t)| i..i + t.len());
                        if let Some(r) = word {
                            s.history.close();
                            s.selected = r;
                        }
                    } else if e.modifiers.shift {
                        s.select_to(n, cx)
                    } else {
                        s.move_to(n, cx)
                    }
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _: &MouseUpEvent, _, _| s.selecting = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _: &MouseUpEvent, _, _| s.selecting = false),
            )
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                if s.selecting {
                    s.select_to(s.index_at(e.position), cx)
                }
            }))
            .child(InputElement { input: cx.entity() })
    }
}
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("BackchatInput")),
        KeyBinding::new("delete", Delete, Some("BackchatInput")),
        KeyBinding::new("left", Left, Some("BackchatInput")),
        KeyBinding::new("right", Right, Some("BackchatInput")),
        KeyBinding::new("up", Up, Some("BackchatInput")),
        KeyBinding::new("down", Down, Some("BackchatInput")),
        KeyBinding::new("shift-left", SelectLeft, Some("BackchatInput")),
        KeyBinding::new("shift-right", SelectRight, Some("BackchatInput")),
        KeyBinding::new("cmd-a", SelectAll, Some("BackchatInput")),
        KeyBinding::new("cmd-c", Copy, Some("BackchatInput")),
        KeyBinding::new("cmd-x", Cut, Some("BackchatInput")),
        KeyBinding::new("cmd-v", Paste, Some("BackchatInput")),
        KeyBinding::new("cmd-z", Undo, Some("BackchatInput")),
        KeyBinding::new("cmd-shift-z", Redo, Some("BackchatInput")),
        KeyBinding::new("home", MenuHome, Some("BackchatInput")),
        KeyBinding::new("end", MenuEnd, Some("BackchatInput")),
        KeyBinding::new("cmd-left", Home, Some("BackchatInput")),
        KeyBinding::new("cmd-right", End, Some("BackchatInput")),
        KeyBinding::new("tab", Complete, Some("BackchatInput")),
        KeyBinding::new("cmd-enter", ForceSubmit, Some("BackchatInput")),
        KeyBinding::new("ctrl-enter", ForceSubmit, Some("BackchatInput")),
        KeyBinding::new("enter", Submit, Some("BackchatInput")),
        KeyBinding::new("alt-enter", Queue, Some("BackchatInput")),
        KeyBinding::new("shift-enter", Newline, Some("BackchatInput")),
        KeyBinding::new("escape", Escape, Some("BackchatInput")),
    ]);
}

#[cfg(test)]
mod boundary_tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn placeholder_and_unicode_hit_offsets_are_valid() {
        assert_eq!(byte_boundary("", 12), 0);
        for i in 0..24 {
            let b = byte_boundary("中😀a", i);
            assert!("中😀a".is_char_boundary(b));
            assert!(b <= 8);
        }
        assert_eq!(normalized_range("中😀a", 99..1), 0..8);
        assert_eq!(utf16_to_utf8("中😀a", 3), 7);
    }
}
