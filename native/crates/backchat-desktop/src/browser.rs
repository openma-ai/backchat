//! Native GPUI surface for Chromium pixels and standard input/IME forwarding.
use backchat_core::browser::{BrowserService, BrowserTab};
use gpui::*;
use serde_json::{Value, json};
use std::{ops::Range, sync::Arc, time::Duration};
#[derive(Clone)]
pub struct BrowserEvent(pub Value);
pub struct BrowserView {
    pub focus: FocusHandle,
    tab: BrowserTab,
    frame: Option<Arc<RenderImage>>,
    bounds: Bounds<Pixels>,
    dimensions: (u32, u32),
    marked: String,
    ime_bounds: Option<Bounds<Pixels>>,
    pub error: Option<String>,
}
impl EventEmitter<BrowserEvent> for BrowserView {}
impl BrowserView {
    pub fn from_tab(tab: BrowserTab, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;
                if view.update(cx, |s, cx| s.poll(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            focus: cx.focus_handle(),
            tab,
            frame: None,
            bounds: Bounds::default(),
            dimensions: (800, 600),
            marked: String::new(),
            ime_bounds: None,
            error: None,
        }
    }
    pub fn page_bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }
    pub fn snapshot(&self) -> Option<Arc<RenderImage>> {
        self.frame.clone()
    }
    pub fn tab_id(&self) -> &str {
        &self.tab.id
    }
    pub fn url(&self) -> &str {
        &self.tab.url
    }
    pub fn title(&self) -> &str {
        &self.tab.title
    }
    pub fn loading(&self) -> bool {
        self.tab.loading
    }
    pub fn can_back(&self) -> bool {
        self.tab.can_back
    }
    pub fn can_forward(&self) -> bool {
        self.tab.can_forward
    }
    pub fn navigate(&mut self, url: &str, cx: &mut Context<Self>) {
        if let Err(e) = self.tab.navigate(url) {
            self.error = Some(e.to_string())
        }
        cx.notify();
    }
    pub fn command(&mut self, value: Value, cx: &mut Context<Self>) {
        if matches!(
            value["op"].as_str(),
            Some("reload" | "navigate" | "back" | "forward")
        ) {
            self.error = None;
        }
        if let Err(e) = self.tab.send(value) {
            self.error = Some(e.to_string())
        }
        cx.notify();
    }
    pub fn cdp(&mut self, method: &str, params: Value) -> anyhow::Result<u64> {
        self.tab.dispatch(method, params)
    }
    pub fn take_response(&mut self, id: u64) -> Option<Value> {
        self.tab.take_response(id)
    }
    fn poll(&mut self, cx: &mut Context<Self>) {
        let events = self.tab.poll();
        let changed = !events.is_empty();
        for e in events {
            if e["event"] == "loading" && e["loading"] == true {
                self.error = None;
            }
            if e["event"] == "imeBounds" {
                self.ime_bounds = e["bounds"]
                    .as_array()
                    .and_then(|rows| rows.last())
                    .map(|r| {
                        Bounds::new(
                            point(
                                px(r["x"].as_f64().unwrap_or(0.) as f32),
                                px(r["y"].as_f64().unwrap_or(0.) as f32),
                            ),
                            size(
                                px(r["width"].as_f64().unwrap_or(1.) as f32),
                                px(r["height"].as_f64().unwrap_or(18.) as f32),
                            ),
                        )
                    });
            }
            cx.emit(BrowserEvent(e));
        }
        match self.tab.frame() {
            Ok(Some(f)) => {
                if let Some(buffer) = image::RgbaImage::from_raw(f.width, f.height, f.bgra) {
                    self.frame = Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])));
                    cx.notify();
                }
            }
            Err(e) => self.error = Some(e.to_string()),
            _ => {}
        }
        if self.tab.error.is_some() {
            self.error = self.tab.error.clone()
        }
        if changed {
            cx.notify();
        }
    }
    fn mouse(
        &mut self,
        p: Point<Pixels>,
        kind: &str,
        button: MouseButton,
        mods: Modifiers,
        count: usize,
        cx: &mut Context<Self>,
    ) {
        self.command(json!({"op":"mouse","kind":kind,"x":f32::from(p.x-self.bounds.left()) as i32,"y":f32::from(p.y-self.bounds.top()) as i32,"button":if button==MouseButton::Right{"right"}else if button==MouseButton::Middle{"middle"}else{"left"},"modifiers":modifiers(mods),"count":count}),cx);
    }
    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let key = k.key.as_str();
        let code = key_code(key);
        if k.modifiers.platform {
            let command = match key {
                "a" => Some("selectAll"),
                "c" => Some("copy"),
                "v" => Some("paste"),
                "x" => Some("cut"),
                "z" => Some(if k.modifiers.shift { "redo" } else { "undo" }),
                _ => None,
            };
            if let Some(command) = command {
                let _ = self.tab.send(json!({"op":"edit","action":command}));
                cx.stop_propagation();
            }
            return;
        }
        self.command(
            json!({"op":"key","kind":"down","code":code,"modifiers":modifiers(k.modifiers)}),
            cx,
        );
        if matches!(
            key,
            "enter"
                | "tab"
                | "backspace"
                | "escape"
                | "delete"
                | "left"
                | "right"
                | "up"
                | "down"
                | "home"
                | "end"
                | "pageup"
                | "pagedown"
        ) {
            if key == "enter" {
                self.insert("\r", cx)
            }
            cx.stop_propagation();
        }
    }
    fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        let _ = self.tab.dispatch("Input.insertText", json!({"text":text}));
        cx.notify();
    }
}
impl Focusable for BrowserView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl EntityInputHandler for BrowserView {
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
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked.clear();
        let _ = self.tab.dispatch(
            "Input.imeSetComposition",
            json!({"text":"","selectionStart":0,"selectionEnd":0}),
        );
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked.clear();
        self.insert(text, cx)
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = text.into();
        let n = text.encode_utf16().count();
        let sel = selection.unwrap_or(n..n);
        let _ = self.tab.dispatch(
            "Input.imeSetComposition",
            json!({"text":text,"selectionStart":sel.start,"selectionEnd":sel.end}),
        );
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.ime_bounds
            .map(|rect| Bounds::new(self.bounds.origin + rect.origin, rect.size))
            .or(Some(bounds))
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
impl Render for BrowserView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().id("chromium-page").track_focus(&self.focus).key_context("BrowserPage").size_full().overflow_hidden()
 .on_key_down(cx.listener(Self::key))
 .on_key_up(cx.listener(|s,e:&KeyUpEvent,_,cx|{if !e.keystroke.modifiers.platform{s.command(json!({"op":"key","kind":"up","code":key_code(&e.keystroke.key),"modifiers":modifiers(e.keystroke.modifiers)}),cx);}}))
 .on_mouse_down(MouseButton::Left,cx.listener(|s,e:&MouseDownEvent,w,cx|{w.focus(&s.focus);s.command(json!({"op":"focus","focused":true}),cx);s.mouse(e.position,"down",e.button,e.modifiers,e.click_count,cx)}))
 .on_mouse_up(MouseButton::Left,cx.listener(|s,e:&MouseUpEvent,_,cx|s.mouse(e.position,"up",e.button,e.modifiers,e.click_count,cx)))
 .on_mouse_down(MouseButton::Right,cx.listener(|s,e:&MouseDownEvent,w,cx|{w.focus(&s.focus);s.mouse(e.position,"down",e.button,e.modifiers,e.click_count,cx)}))
 .on_mouse_up(MouseButton::Right,cx.listener(|s,e:&MouseUpEvent,_,cx|s.mouse(e.position,"up",e.button,e.modifiers,e.click_count,cx)))
 .on_mouse_move(cx.listener(|s,e:&MouseMoveEvent,_,cx|s.mouse(e.position,"move",e.pressed_button.unwrap_or(MouseButton::Left),e.modifiers,0,cx)))
 .on_scroll_wheel(cx.listener(|s,e:&ScrollWheelEvent,_,cx|{let delta=e.delta.pixel_delta(px(16.));s.command(json!({"op":"mouse","kind":"wheel","x":f32::from(e.position.x-s.bounds.left()) as i32,"y":f32::from(e.position.y-s.bounds.top()) as i32,"dx":f32::from(delta.x) as i32,"dy":f32::from(delta.y) as i32,"modifiers":modifiers(e.modifiers)}),cx)}))
 .child(BrowserSurface{view:cx.entity()})
    }
}
struct BrowserSurface {
    view: Entity<BrowserView>,
}
impl IntoElement for BrowserSurface {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for BrowserSurface {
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
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        cx: &mut App,
    ) {
        self.view.update(cx, |s, cx| {
            s.bounds = bounds;
            let dimensions = (
                f32::from(bounds.size.width).round().max(1.) as u32,
                f32::from(bounds.size.height).round().max(1.) as u32,
            );
            if dimensions != s.dimensions {
                s.dimensions = dimensions;
                let _ = s
                    .tab
                    .send(json!({"op":"resize","width":dimensions.0,"height":dimensions.1}));
                cx.notify();
            }
        });
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) {
        let s = self.view.read(cx);
        w.handle_input(
            &s.focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );
        if let Some(frame) = &s.frame {
            let _ = w.paint_image(bounds, Corners::default(), frame.clone(), 0, false);
        }
    }
}
fn modifiers(m: Modifiers) -> u32 {
    (if m.shift { 2 } else { 0 })
        | (if m.control { 4 } else { 0 })
        | (if m.alt { 8 } else { 0 })
        | (if m.platform { 128 } else { 0 })
}

fn key_code(key: &str) -> i32 {
    match key {
        "backspace" => 8,
        "tab" => 9,
        "enter" => 13,
        "escape" => 27,
        "space" => 32,
        "pageup" => 33,
        "pagedown" => 34,
        "end" => 35,
        "home" => 36,
        "left" => 37,
        "up" => 38,
        "right" => 39,
        "down" => 40,
        "delete" => 46,
        _ => key
            .chars()
            .next()
            .filter(|_| key.chars().count() == 1)
            .map(|c| c.to_ascii_uppercase() as i32)
            .unwrap_or(0),
    }
}
