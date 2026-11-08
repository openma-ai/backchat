//! Original styles/index.css disclosure motion: intrinsic height + opacity,
//! 220ms cubic-bezier(.32,.72,0,1), with a 1ms reduced-motion transition.
use gpui::{prelude::*, *};
use std::time::{Duration, Instant};

const DURATION: Duration = Duration::from_millis(220);
const REDUCED_DURATION: Duration = Duration::from_millis(1);

pub fn collapse(id: impl Into<ElementId>, open: bool, body: impl IntoElement) -> Collapse {
    let body = body.into_any_element();
    collapse_lazy(id, open, move |_, _| body)
}
/// The factory is not invoked for an initially or fully closed subtree. It is
/// invoked while closing, until the same height/opacity transition completes.
pub fn collapse_lazy(
    id: impl Into<ElementId>,
    open: bool,
    body: impl FnOnce(&mut Window, &mut App) -> AnyElement + 'static,
) -> Collapse {
    Collapse {
        id: id.into(),
        open,
        body: Some(Box::new(body)),
        lightweight: false,
        mount: MountPolicy::WhileOpen,
        immediate: false,
    }
}
#[derive(Clone, Copy)]
enum MountPolicy { WhileOpen, AfterFirstOpen, Always }
pub struct Collapse {
    id: ElementId,
    open: bool,
    body: Option<Box<dyn FnOnce(&mut Window, &mut App) -> AnyElement>>,
    lightweight: bool,
    mount: MountPolicy,
    immediate: bool,
}
impl Collapse {
    /// HTML hidden/inert groups change visibility without a height transition.
    pub fn immediate(mut self) -> Self { self.immediate = true; self }
    /// Shared process content mounts on first open and retains nested UI state.
    pub fn retain_after_open(mut self) -> Self { self.mount=MountPolicy::AfterFirstOpen;self }
    /// Shared thought and grouped-event bodies use hidden/inert, not unmount.
    pub fn always_mounted(mut self) -> Self { self.mount=MountPolicy::Always;self }
    pub fn lightweight(mut self) -> Self {
        self.lightweight = true;
        self
    }
}
impl IntoElement for Collapse {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

#[derive(Clone)]
struct Motion {
    open: bool,
    measured: Option<f32>,
    from_height: f32,
    target_height: f32,
    from_opacity: f32,
    started: Instant,
}
impl Motion {
    fn new(open: bool, now: Instant) -> Self {
        Self {
            open,
            measured: None,
            from_height: 0.,
            target_height: 0.,
            from_opacity: 0.,
            started: now,
        }
    }
    fn sample(&self, now: Instant, duration: Duration) -> (f32, f32, bool) {
        let t = now.saturating_duration_since(self.started).as_secs_f32() / duration.as_secs_f32();
        let eased = ease_soft(t.clamp(0., 1.));
        let target_opacity = if self.open { 1. } else { 0. };
        (
            self.from_height + (self.target_height - self.from_height) * eased,
            self.from_opacity + (target_opacity - self.from_opacity) * eased,
            t < 1.,
        )
    }
    fn set_open(&mut self, open: bool, now: Instant, duration: Duration) {
        if open == self.open {
            return;
        }
        let (height, opacity, _) = self.sample(now, duration);
        self.open = open;
        self.from_height = height;
        self.from_opacity = opacity;
        self.target_height = if open {
            self.measured.unwrap_or(0.)
        } else {
            0.
        };
        self.started = now;
    }
    fn measure(&mut self, height: f32, now: Instant, duration: Duration) -> bool {
        if self.measured.is_some_and(|old| (old - height).abs() < 0.25) {
            return false;
        }
        let first = self.measured.is_none();
        self.measured = Some(height);
        if self.open {
            if first {
                self.from_height = 0.;
                self.from_opacity = 0.;
                self.started = now;
            } else if !self.sample(now, duration).2 {
                self.from_height = height;
            }
            self.target_height = height;
        }
        self.open
    }
}
/// Invert cubic x(t); evaluating y at wall-clock progress directly is not CSS easing.
fn ease_soft(progress: f32) -> f32 {
    if progress <= 0. {
        return 0.;
    }
    if progress >= 1. {
        return 1.;
    }
    let mut lo = 0.;
    let mut hi = 1.;
    for _ in 0..24 {
        let t = (lo + hi) * 0.5;
        let x = 3. * (1. - t) * (1. - t) * t * 0.32 + t * t * t;
        if x < progress { lo = t } else { hi = t }
    }
    let t = (lo + hi) * 0.5;
    3. * (1. - t) * (1. - t) * t * 0.72 + 3. * (1. - t) * t * t + t * t * t
}
#[cfg(target_os = "macos")]
fn reduced_motion() -> bool {
    use objc::{class, msg_send, runtime::Object, sel, sel_impl};
    unsafe {
        let workspace: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
        msg_send![workspace, accessibilityDisplayShouldReduceMotion]
    }
}
#[cfg(not(target_os = "macos"))]
fn reduced_motion() -> bool {
    false
}

pub struct FrameState {
    child: Option<AnyElement>,
    child_layout: Option<LayoutId>,
    visible: bool,
    opacity: f32,
    duration: Duration,
}
impl Element for Collapse {
    type RequestLayoutState = FrameState;
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        w: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, FrameState) {
        let now = Instant::now();
        let duration = if reduced_motion() {
            REDUCED_DURATION
        } else {
            DURATION
        };
        let (height, opacity, animating, measured) =
            w.with_element_state(id.unwrap(), |state: Option<Motion>, _| {
                let mut state = state.unwrap_or_else(|| Motion::new(self.open, now));
                state.set_open(self.open, now, duration);
                let (height, opacity, active) = state.sample(now, duration);
                ((height, opacity, active, state.measured), state)
            });
        let (height, opacity, animating) = if self.immediate { (if self.open { measured.unwrap_or(0.) } else { 0. }, if self.open { 1. } else { 0. }, false) } else { (height, opacity, animating) };
        let retain = matches!(self.mount, MountPolicy::Always)
            || matches!(self.mount, MountPolicy::AfterFirstOpen) && measured.is_some();
        if !self.open && height <= 0. && opacity <= 0. && !retain {
            let layout = w.request_layout(
                Style {
                    size: size(relative(1.).into(), px(0.).into()),
                    flex_shrink: 0.,
                    ..Default::default()
                },
                [],
                cx,
            );
            return (
                layout,
                FrameState {
                    child: None,
                    child_layout: None,
                    visible: false,
                    opacity: 0.,
                    duration,
                },
            );
        }
        let body = self.body.take().expect("disclosure laid out once")(w, cx);
        let mut inner = div()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .opacity(opacity)
            .child(body);
        if !self.open {
            inner = inner
                .capture_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .capture_any_mouse_up(|_, _, cx| cx.stop_propagation())
                .capture_key_down(|_, _, cx| cx.stop_propagation())
                .capture_key_up(|_, _, cx| cx.stop_propagation());
        }
        let mut child = inner.into_any_element();
        let child_layout = child.request_layout(w, cx);
        let auto = self.open && (self.immediate || measured.is_some() && (!animating || self.lightweight));
        let layout_height = if auto {
            Length::Auto
        } else {
            px(if self.lightweight { 0. } else { height.max(0.) }).into()
        };
        let style = Style {
            display: Display::Block,
            flex_shrink: 0.,
            size: size(relative(1.).into(), layout_height),
            min_size: size(px(0.).into(), px(0.).into()),
            ..Default::default()
        };
        let layout = w.request_layout(style, [child_layout], cx);
        if animating && (self.open || height > 0. || opacity > 0.) {
            w.request_animation_frame();
        }
        (
            layout,
            FrameState {
                child: Some(child),
                child_layout: Some(child_layout),
                visible: auto || height > 0.,
                opacity,
                duration,
            },
        )
    }
    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut FrameState,
        w: &mut Window,
        cx: &mut App,
    ) {
        let Some(child_layout) = state.child_layout else {
            #[cfg(debug_assertions)]
            record(id.unwrap(), self.open, bounds.size.height, bounds.size.width, px(0.), 0., 0., w);
            return;
        };
        // Block layout can collapse the body's top margin through the inner
        // wrapper. Its border-box height alone then omits that occupied space.
        // Measure through the child's bottom from our origin, as ResizeObserver
        // observes the complete collapse inner in the original implementation.
        let child_bounds=w.layout_bounds(child_layout);
        let natural: f32 = (child_bounds.bottom()-bounds.top()).max(child_bounds.size.height).into();
        let changed = w.with_element_state(id.unwrap(), |motion: Option<Motion>, _| {
            let mut motion = motion.expect("disclosure motion initialized");
            let changed = motion.measure(natural, Instant::now(), state.duration);
            (changed, motion)
        });
        if changed {
            w.request_animation_frame();
        }
        if state.visible {
            w.with_content_mask(
                Some(ContentMask {
                    bounds: bounds.dilate(px(2.)),
                }),
                |w| {
                    if self.open {
                        state.child.as_mut().unwrap().prepaint(w, cx);
                    } else {
                        crate::accessibility::without_subtree(w, |w| {
                            state.child.as_mut().unwrap().prepaint(w, cx)
                        });
                    }
                },
            );
        }
        #[cfg(debug_assertions)]
        record(
            id.unwrap(),
            self.open,
            bounds.size.height,
            bounds.size.width,
            w.layout_bounds(child_layout).size.width,
            natural,
            state.opacity,
            w,
        );
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut FrameState,
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) {
        if state.visible {
            w.with_content_mask(
                Some(ContentMask {
                    bounds: bounds.dilate(px(2.)),
                }),
                |w| {
                    if self.open {
                        state.child.as_mut().unwrap().paint(w, cx);
                    } else {
                        crate::accessibility::without_subtree(w, |w| {
                            state.child.as_mut().unwrap().paint(w, cx)
                        });
                    }
                },
            );
        }
    }
}
#[cfg(debug_assertions)]
fn records() -> &'static std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>> {
    static VALUES: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>>,
    > = std::sync::OnceLock::new();
    VALUES.get_or_init(Default::default)
}
#[cfg(debug_assertions)]
fn record(
    id: &GlobalElementId,
    open: bool,
    height: Pixels,
    width: Pixels,
    child_width: Pixels,
    natural: f32,
    opacity: f32,
    w: &Window,
) {
    if std::env::var("BACKCHAT_TEST_HOOKS").as_deref() != Ok("1") {
        return;
    }
    let key = format!("{:?}:{id:?}", w.window_handle().window_id());
    let mut records = records().lock().unwrap();
    let mut frames = records.get(&key).and_then(|v| v["frames"].as_array()).cloned().unwrap_or_default();
    let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f64()*1000.;
    frames.push(serde_json::json!({"at":millis,"open":open,"height":f32::from(height),"width":f32::from(width),"intrinsicHeight":natural,"opacity":opacity}));
    if frames.len()>32 { frames.remove(0); }
    records.insert(key,serde_json::json!({"open":open,"height":f32::from(height),"width":f32::from(width),"childWidth":f32::from(child_width),"intrinsicHeight":natural,"opacity":opacity,"reducedMotion":reduced_motion(),"frames":frames}));
}
pub(crate) fn snapshot() -> serde_json::Value {
    #[cfg(debug_assertions)]
    {
        serde_json::to_value(&*records().lock().unwrap()).unwrap_or_default()
    }
    #[cfg(not(debug_assertions))]
    {
        serde_json::Value::Null
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn exact_css_bezier_and_endpoints() {
        assert_eq!(ease_soft(0.), 0.);
        assert_eq!(ease_soft(1.), 1.);
        let mut last = 0.;
        for i in 0..101 {
            let p = ease_soft(i as f32 / 100.);
            assert!(p >= last);
            last = p;
        }
        assert!((ease_soft(0.5) - 0.954809).abs() < 0.001);
    }
    #[test]
    fn intrinsic_measurement_never_flashes_open() {
        let now = Instant::now();
        let mut m = Motion::new(true, now);
        assert_eq!(m.sample(now, DURATION).0, 0.);
        m.measure(240., now, DURATION);
        assert_eq!(m.sample(now, DURATION).0, 0.);
        assert_eq!(m.sample(now + DURATION, DURATION).0, 240.);
    }
    #[test]
    fn interrupted_closing_reverses_from_visible_height() {
        let now = Instant::now();
        let mut m = Motion::new(true, now);
        m.measure(200., now, DURATION);
        let midway = now + Duration::from_millis(90);
        let previous = m.sample(midway, DURATION);
        m.set_open(false, midway, DURATION);
        assert_eq!(m.sample(midway, DURATION).0, previous.0);
        assert_eq!(m.sample(midway, DURATION).1, previous.1);
        let end = midway + DURATION;
        assert_eq!(m.sample(end, DURATION).0, 0.);
        assert_eq!(m.sample(end, DURATION).1, 0.);
    }
    #[test]
    fn reduced_motion_settles_in_one_millisecond() {
        let now = Instant::now();
        let mut m = Motion::new(true, now);
        m.measure(100., now, REDUCED_DURATION);
        assert_eq!(
            m.sample(now + REDUCED_DURATION, REDUCED_DURATION),
            (100., 1., false)
        );
    }
    #[test]
    fn streaming_auto_height_follows_new_intrinsic_size() {
        let now = Instant::now();
        let mut m = Motion::new(true, now);
        m.measure(100., now, DURATION);
        m.measure(240., now + DURATION, DURATION);
        assert_eq!(m.sample(now + DURATION, DURATION).0, 240.);
    }
}
