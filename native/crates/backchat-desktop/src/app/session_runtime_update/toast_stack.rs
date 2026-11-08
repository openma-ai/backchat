//! Sonner 2.0.7 geometry, clocks and pointer rules (top-right task-lifecycle).
use super::*;
use std::{cell::RefCell, rc::Rc};
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Frame {
    pub x: f32,
    pub y: f32,
    pub height: f32,
    pub scale: f32,
    pub opacity: f32,
    pub content: f32,
}
impl Frame {
    fn mix(self, b: Self, t: f32) -> Self {
        Self {
            x: self.x + (b.x - self.x) * t,
            y: self.y + (b.y - self.y) * t,
            height: self.height + (b.height - self.height) * t,
            scale: self.scale + (b.scale - self.scale) * t,
            opacity: self.opacity + (b.opacity - self.opacity) * t,
            content: self.content + (b.content - self.content) * t,
        }
    }
}
#[derive(Clone)]
struct Motion {
    from: Frame,
    target: Frame,
    at: Instant,
    duration: f32,
    ease_out: bool,
}
impl Motion {
    fn sample(&self, now: Instant) -> Frame {
        let t = (now.saturating_duration_since(self.at).as_secs_f32() / self.duration.max(0.0001))
            .min(1.);
        self.from.mix(self.target, ease(t, self.ease_out))
    }
    fn target(&mut self, target: Frame, now: Instant, duration: f32, ease_out: bool) {
        if self.target != target {
            self.from = self.sample(now);
            self.target = target;
            self.at = now;
            self.duration = duration;
            self.ease_out = ease_out
        }
    }
}
#[derive(Clone)]
pub(super) struct Card {
    height: f32,
    motion: Option<Motion>,
    pub removed: Option<Instant>,
    pub swipe: Option<(f32, f32)>,
    exit_frame: Option<Frame>,
    pub remaining: Option<Duration>,
    tick: Instant,
    pub bounds: Option<Bounds<Pixels>>,
    pub frame: Option<Frame>,
    pub frames: Vec<Value>,
}
impl Card {
    fn new(duration: Option<Duration>, now: Instant) -> Self {
        Self {
            height: 0.,
            motion: None,
            removed: None,
            swipe: None,
            exit_frame: None,
            remaining: duration,
            tick: now,
            bounds: None,
            frame: None,
            frames: vec![],
        }
    }
}
#[derive(Clone)]
struct Drag {
    key: String,
    start: Point<Pixels>,
    at: Instant,
    axis: Option<bool>,
    delta: (f32, f32),
}
#[derive(Default)]
pub(super) struct StackState {
    pub cards: HashMap<String, Card>,
    pub expanded: bool,
    pub hovered: bool,
    drag: Option<Drag>,
    pub hidden: bool,
    pub bottom: bool,
    pub focus: Option<FocusHandle>,
    pub previous_focus: Option<FocusHandle>,
}
pub(super) type Shared = Rc<RefCell<StackState>>;
impl StackState {
    pub fn put(&mut self, key: &str, kind_changed: bool, duration: Option<Duration>) {
        let now = Instant::now();
        let card = self
            .cards
            .entry(key.into())
            .or_insert_with(|| Card::new(duration, now));
        if kind_changed {
            card.remaining = duration;
            card.tick = now;
        }
        // Sonner retains its removed state until the 200ms unmount even if
        // the same ID is updated meanwhile (captured in the actual package).
    }
    pub fn dismiss(&mut self, key: &str, swipe: Option<(f32, f32)>) {
        if let Some(c) = self.cards.get_mut(key) {
            if c.removed.is_none() {
                let now = Instant::now();
                c.removed = Some(now);
                c.swipe = swipe;
                c.exit_frame = c.frame;
                if let (Some(frame), Some(motion)) = (c.frame, c.motion.as_mut()) {
                    motion.from = frame;
                    motion.target = frame;
                    motion.at = now;
                }
            }
        }
    }
    pub fn hover(&mut self, over: bool) {
        self.clock(Instant::now());
        self.hovered = over;
        if over {
            self.expanded = true
        } else if self.drag.is_none() {
            self.expanded = false
        }
    }
    pub fn clock(&mut self, now: Instant) -> bool {
        let paused = self.expanded || self.drag.is_some() || self.hidden;
        let mut changed = false;
        for card in self.cards.values_mut() {
            if !paused && card.removed.is_none() {
                if let Some(left) = &mut card.remaining {
                    *left = left.saturating_sub(now.saturating_duration_since(card.tick));
                    if left.is_zero() {
                        card.removed = Some(now);
                        changed = true;
                    }
                }
            }
            card.tick = now;
        }
        changed
    }
    pub fn down(&mut self, key: &str, point: Point<Pixels>) {
        self.clock(Instant::now());
        self.hovered = true;
        self.expanded = true;
        self.drag = Some(Drag {
            key: key.into(),
            start: point,
            at: Instant::now(),
            axis: None,
            delta: (0., 0.),
        });
    }
    pub fn moving(&mut self, point: Point<Pixels>) -> bool {
        let bottom = self.bottom;
        let Some(d) = &mut self.drag else {
            return false;
        };
        let x = f32::from(point.x - d.start.x);
        let y = f32::from(point.y - d.start.y);
        if d.axis.is_none() && (x.abs() > 1. || y.abs() > 1.) {
            d.axis = Some(x.abs() > y.abs());
        }
        d.delta = match d.axis {
            Some(true) => (if x >= 0. { x } else { damp(x) }, 0.),
            Some(false) => (0., if (y >= 0.) == bottom { y } else { damp(y) }),
            None => (0., 0.),
        };
        true
    }
    pub fn up(&mut self) -> bool {
        self.clock(Instant::now());
        let Some(d) = self.drag.take() else {
            return false;
        };
        let amount = if d.axis == Some(true) {
            d.delta.0
        } else {
            d.delta.1
        };
        let elapsed = d.at.elapsed().as_secs_f32() * 1000.;
        if amount.abs() >= 45. || amount.abs() / elapsed.max(0.001) > 0.11 {
            self.dismiss(&d.key, Some(d.delta));
        } else if let Some(c) = self.cards.get_mut(&d.key) {
            if let (Some(frame), Some(motion)) = (c.frame, c.motion.as_mut()) {
                motion.from = frame;
                motion.at = Instant::now();
                motion.duration = 0.4;
                motion.ease_out = false;
            }
        }
        self.expanded = self.hovered;
        self.clock(Instant::now());
        true
    }
    fn frame(
        &mut self,
        key: &str,
        index: usize,
        offset: f32,
        front: f32,
        width: f32,
        now: Instant,
        reduced: bool,
    ) -> Frame {
        let c = self.cards.get_mut(key).unwrap();
        let duration = if reduced { 0.0001 } else { 0.4 };
        let mut target = Frame {
            x: 0.,
            y: if self.bottom {
                if self.expanded {
                    front - c.height - offset
                } else {
                    -14. * index as f32
                }
            } else if self.expanded {
                offset
            } else {
                14. * index as f32
            },
            height: if self.expanded || index == 0 {
                c.height
            } else {
                front
            },
            scale: if self.expanded {
                1.
            } else {
                1. - 0.05 * index as f32
            },
            opacity: if index < 3 { 1. } else { 0. },
            content: if self.expanded || index == 0 { 1. } else { 0. },
        };
        if c.motion.is_none() {
            let from = Frame {
                y: if self.bottom { front } else { -c.height },
                opacity: 0.,
                ..target
            };
            c.motion = Some(Motion {
                from,
                target,
                at: now,
                duration,
                ease_out: false,
            });
        }
        if c.removed.is_some() {
            let old = c.exit_frame.unwrap_or(c.motion.as_ref().unwrap().target);
            target = old;
            target.opacity = 0.;
            if let Some((x, y)) = c.swipe {
                target.x = old.x + if x == 0. { 0. } else { width * x.signum() };
                target.y = old.y + if y == 0. { 0. } else { old.height * y.signum() };
            } else {
                target.y = if self.bottom {
                    if index == 0 {
                        front
                    } else if self.expanded {
                        front - offset
                    } else {
                        c.height * 0.4
                    }
                } else if index == 0 {
                    -c.height
                } else if self.expanded {
                    offset - c.height
                } else {
                    c.height * 0.4
                };
            }
        }
        let motion = c.motion.as_mut().unwrap();
        motion.target(
            target,
            now,
            if c.swipe.is_some() {
                if reduced { 0.0001 } else { 0.2 }
            } else {
                duration
            },
            c.swipe.is_some(),
        );
        let mut frame = motion.sample(now);
        if let Some(d) = &self.drag {
            if d.key == key {
                frame = motion.target;
                frame.x += d.delta.0;
                frame.y += d.delta.1;
            }
        }
        c.frame = Some(frame);
        frame
    }
    pub fn snapshot(&self) -> Value {
        json!({"expanded":self.expanded,"hovered":self.hovered,"hidden":self.hidden,"dragging":self.drag.as_ref().map(|d|&d.key),"cards":self.cards.iter().map(|(id,c)|(id.clone(),json!({"height":c.height,"removed":c.removed.is_some(),"remainingMs":c.remaining.map(|v|v.as_millis()),"frame":c.frame.map(|f|json!({"x":f.x,"y":f.y,"height":f.height,"scale":f.scale,"opacity":f.opacity,"contentOpacity":f.content})),"bounds":c.bounds.map(|b|json!({"x":f32::from(b.origin.x),"y":f32::from(b.origin.y),"width":f32::from(b.size.width),"height":f32::from(b.size.height)})),"frames":c.frames}))).collect::<HashMap<_,_>>()})
    }
}
fn damp(delta: f32) -> f32 {
    delta / (1.5 + delta.abs() / 20.)
}
fn ease(t: f32, out: bool) -> f32 {
    if t <= 0. {
        return 0.;
    }
    if t >= 1. {
        return 1.;
    }
    let (mut lo, mut hi) = (0f32, 1f32);
    for _ in 0..22 {
        let u = (lo + hi) * 0.5;
        let x = 3. * (1. - u).powi(2) * u * if out { 0. } else { 0.25 }
            + 3. * (1. - u) * u * u * if out { 0.58 } else { 0.25 }
            + u * u * u;
        if x < t { lo = u } else { hi = u }
    }
    let u = (lo + hi) * 0.5;
    3. * (1. - u).powi(2) * u * if out { 0. } else { 0.1 } + 3. * (1. - u) * u * u + u * u * u
}
#[cfg(target_os = "macos")]
fn reduced() -> bool {
    use objc::{class, msg_send, runtime::Object, sel, sel_impl};
    unsafe {
        let ws: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
        msg_send![ws, accessibilityDisplayShouldReduceMotion]
    }
}
#[cfg(not(target_os = "macos"))]
fn reduced() -> bool {
    false
}
pub(super) fn hidden(w: &Window) -> bool {
    #[cfg(target_os = "macos")]
    {
        use objc::{msg_send, runtime::Object, sel, sel_impl};
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = HasWindowHandle::window_handle(w) {
            if let RawWindowHandle::AppKit(handle) = handle.as_raw() {
                unsafe {
                    let view = handle.ns_view.as_ptr() as *mut Object;
                    let window: *mut Object = msg_send![view, window];
                    let mini: bool = msg_send![window, isMiniaturized];
                    let visible: bool = msg_send![window, isVisible];
                    return mini || !visible;
                }
            }
        }
    }
    false
}
pub(super) struct ToastStack {
    pub view: WeakEntity<Backchat>,
    pub keys: Vec<String>,
    pub state: Shared,
    pub selection: Rc<RefCell<crate::selection::TextSelection>>,
    pub width: f32,
}
pub(super) struct StackLayout {
    cards: Vec<(String, AnyElement, Frame)>,
    height: f32,
    hover_top: f32,
    hover_bottom: f32,
}
impl IntoElement for ToastStack {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for ToastStack {
    type RequestLayoutState = StackLayout;
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        Some(
            if self.state.borrow().bottom {
                "sonner-generic-stack"
            } else {
                "sonner-native-stack"
            }
            .into(),
        )
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        w: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, StackLayout) {
        self.selection.borrow_mut().begin_frame();
        let space = size(
            AvailableSpace::Definite(px(self.width)),
            AvailableSpace::MinContent,
        );
        for key in &self.keys {
            if let Ok(Some(mut row)) = self
                .view
                .update(cx, |s, cx| s.runtime_toast_row(key, None, cx))
            {
                let natural = row.layout_as_root(space, w, cx);
                if let Some(c) = self.state.borrow_mut().cards.get_mut(key) {
                    c.height = f32::from(natural.height);
                }
            }
        }
        let now = Instant::now();
        let front = self
            .keys
            .iter()
            .find_map(|k| {
                self.state
                    .borrow()
                    .cards
                    .get(k)
                    .filter(|c| c.removed.is_none())
                    .map(|c| c.height)
            })
            .unwrap_or(0.);
        let mut offset = 0.;
        let bottom = self.state.borrow().bottom;
        let mut height = if bottom { front } else { 0f32 };
        let mut hover_top = 0f32;
        let mut hover_bottom = front;
        let mut cards = vec![];
        for (index, key) in self.keys.iter().enumerate() {
            let mut state = self.state.borrow_mut();
            let Some(c) = state.cards.get(key) else {
                continue;
            };
            let natural = c.height;
            let removed = c.removed.is_some();
            let frame = state.frame(key, index, offset, front, self.width, now, reduced());
            if !removed {
                offset += natural + 14.;
            }
            drop(state);
            if index < 3 {
                let top = frame.y + frame.height * (1. - frame.scale) * 0.5;
                let end = frame.y + frame.height * (1. + frame.scale) * 0.5;
                hover_top = hover_top.min(top);
                hover_bottom = hover_bottom.max(end);
                if !bottom {
                    height = height.max(end);
                }
            }
            if let Ok(Some(mut row)) = self
                .view
                .update(cx, |s, cx| s.runtime_toast_row(key, Some(frame), cx))
            {
                row.layout_as_root(space, w, cx);
                cards.push((key.clone(), row, frame));
            }
        }
        let moving = self.state.borrow().cards.values().any(|c| {
            c.motion
                .as_ref()
                .is_some_and(|m| now.saturating_duration_since(m.at).as_secs_f32() < m.duration)
        });
        if moving {
            w.request_animation_frame();
        }
        let layout = w.request_layout(
            Style {
                size: size(px(self.width).into(), px(height.max(0.)).into()),
                flex_shrink: 0.,
                ..Default::default()
            },
            [],
            cx,
        );
        (
            layout,
            StackLayout {
                cards,
                height,
                hover_top,
                hover_bottom,
            },
        )
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut StackLayout,
        w: &mut Window,
        cx: &mut App,
    ) {
        let hover = Bounds::new(
            bounds.origin + point(px(-7.), px(state.hover_top - 7.)),
            size(
                bounds.size.width + px(7.),
                px(state.hover_bottom - state.hover_top + 7.),
            ),
        )
        .contains(&w.mouse_position());
        {
            let mut stack = self.state.borrow_mut();
            if hover != stack.hovered {
                stack.hover(hover);
                w.request_animation_frame();
            }
        }
        for (key, row, f) in state.cards.iter_mut().rev() {
            let origin = bounds.origin + point(px(f.x), px(f.y));
            let center = origin + point(px(self.width * 0.5), px(f.height * 0.5));
            w.with_element_scale(center, f.scale, |w| {
                if f.opacity > 0.0001 {
                    row.prepaint_at(origin, w, cx);
                } else {
                    w.without_hitboxes(|w| row.prepaint_at(origin, w, cx));
                }
            });
            if let Some(c) = self.state.borrow_mut().cards.get_mut(key) {
                let b = Bounds::new(
                    origin
                        + point(
                            px(self.width * (1. - f.scale) * 0.5),
                            px(f.height * (1. - f.scale) * 0.5),
                        ),
                    size(px(self.width * f.scale), px(f.height * f.scale)),
                );
                c.bounds = Some(b);
                if std::env::var("BACKCHAT_TEST_HOOKS").as_deref() == Ok("1") {
                    c.frames.push(json!({"at":chrono::Utc::now().timestamp_millis(),"x":f32::from(b.origin.x),"y":f32::from(b.origin.y),"width":f32::from(b.size.width),"height":f32::from(b.size.height),"opacity":f.opacity,"contentOpacity":f.content}));
                    if c.frames.len() > 40 {
                        c.frames.remove(0);
                    }
                }
            }
        }
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut StackLayout,
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) {
        for (_, row, f) in state.cards.iter_mut().rev() {
            if f.opacity > 0.0001 {
                let center =
                    bounds.origin + point(px(f.x + self.width * 0.5), px(f.y + f.height * 0.5));
                w.with_paint_scale(center, f.scale, |w| row.paint(w, cx));
            }
        }
        let view = self.view.clone();
        let hover_bounds = Bounds::new(
            bounds.origin + point(px(-7.), px(state.hover_top - 7.)),
            size(
                bounds.size.width + px(7.),
                px(state.hover_bottom - state.hover_top + 7.),
            ),
        );
        let stack = self.state.clone();
        let selection = self.selection.clone();
        w.on_mouse_event(move |e: &MouseMoveEvent, phase, _w, cx| {
            if phase == DispatchPhase::Capture {
                let _ = view.update(cx, |s, cx| {
                    let selecting = selection.borrow_mut().drag_to(e.position);
                    let selected = selection.borrow().selected().is_some()
                        || s.transcript_ui.selection.borrow().selected().is_some();
                    let mut state = stack.borrow_mut();
                    let over = hover_bounds.contains(&e.position);
                    let changed = over != state.hovered || (over && !state.expanded);
                    if changed {
                        state.hover(over);
                    }
                    if (!selected && state.moving(e.position)) || changed || selecting {
                        cx.notify();
                    }
                });
            }
        });
        let view = self.view.clone();
        let stack = self.state.clone();
        let selection = self.selection.clone();
        w.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                let _ = view.update(cx, |_, cx| {
                    let selecting = selection.borrow().dragging;
                    selection.borrow_mut().dragging = false;
                    if stack.borrow_mut().up() || selecting {
                        cx.notify();
                    }
                });
            }
        });
        let _ = state.height;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn bottom_stack_preserves_bottom_anchor_and_reverses_swipe_direction() {
        let now = Instant::now();
        let mut s = StackState {
            bottom: true,
            ..Default::default()
        };
        for (id, height) in [("front", 52.), ("older", 72.)] {
            s.cards
                .insert(id.into(), Card::new(Some(Duration::from_secs(4)), now));
            s.cards.get_mut(id).unwrap().height = height;
        }
        s.frame("older", 1, 66., 52., 356., now, false);
        let collapsed = s.frame(
            "older",
            1,
            66.,
            52.,
            356.,
            now + Duration::from_secs(1),
            false,
        );
        assert_eq!(collapsed.y, -14.);
        assert_eq!(collapsed.height, 52.);
        s.expanded = true;
        s.frame(
            "older",
            1,
            66.,
            52.,
            356.,
            now + Duration::from_secs(1),
            false,
        );
        let expanded = s.frame(
            "older",
            1,
            66.,
            52.,
            356.,
            now + Duration::from_secs(2),
            false,
        );
        assert_eq!(expanded.y, -86.);
        assert_eq!(expanded.height, 72.);
        s.down("front", point(px(0.), px(0.)));
        s.moving(point(px(0.), px(52.)));
        assert_eq!(s.drag.as_ref().unwrap().delta, (0., 52.));
        s.up();
        assert!(s.cards["front"].removed.is_some());
    }
    #[::core::prelude::v1::test]
    fn update_during_close_does_not_cancel_original_unmount() {
        let mut s = StackState::default();
        s.put("same", true, None);
        s.dismiss("same", None);
        let removed = s.cards["same"].removed;
        s.put("same", false, None);
        assert_eq!(s.cards["same"].removed, removed);
        assert!(removed.is_some());
    }
    #[::core::prelude::v1::test]
    fn clock_pauses_only_elapsed_running_interval() {
        let now = Instant::now();
        let mut s = StackState::default();
        s.cards.insert(
            "one".into(),
            Card::new(Some(Duration::from_millis(2400)), now),
        );
        s.clock(now + Duration::from_millis(400));
        assert_eq!(s.cards["one"].remaining, Some(Duration::from_millis(2000)));
        s.expanded = true;
        s.clock(now + Duration::from_secs(10));
        assert_eq!(s.cards["one"].remaining, Some(Duration::from_millis(2000)));
        s.expanded = false;
        s.clock(now + Duration::from_millis(11000));
        assert_eq!(s.cards["one"].remaining, Some(Duration::from_millis(1000)));
    }
    #[::core::prelude::v1::test]
    fn css_ease_and_resistance() {
        assert!((ease(0.5, false) - 0.8024).abs() < 0.001);
        assert!((damp(-60.) + 13.33333).abs() < 0.001);
        assert!((ease(0.5, true) - 0.68464).abs() < 0.001);
    }
    #[::core::prelude::v1::test]
    fn original_scale_offset_and_visibility() {
        let now = Instant::now();
        let mut s = StackState::default();
        for i in 0..4 {
            s.cards.insert(i.to_string(), Card::new(None, now));
            s.cards.get_mut(&i.to_string()).unwrap().height = 110.;
            s.frame(&i.to_string(), i, 124. * i as f32, 110., 356., now, false);
        }
        let f = s.frame(
            "1",
            1,
            124.,
            110.,
            356.,
            now + Duration::from_secs(1),
            false,
        );
        assert_eq!(f.scale, 0.95);
        assert_eq!(f.y, 14.);
        assert_eq!(f.content, 0.);
        assert_eq!(
            s.frame(
                "3",
                3,
                372.,
                110.,
                356.,
                now + Duration::from_secs(1),
                false
            )
            .opacity,
            0.
        );
        s.expanded = true;
        s.frame(
            "1",
            1,
            124.,
            110.,
            356.,
            now + Duration::from_secs(1),
            false,
        );
        let f = s.frame(
            "1",
            1,
            124.,
            110.,
            356.,
            now + Duration::from_secs(2),
            false,
        );
        assert_eq!(f.y, 124.);
        assert_eq!(f.scale, 1.);
    }
}
