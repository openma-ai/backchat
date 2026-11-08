//! Optional native UI work observation. Idle/display-sleep time is excluded.
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant, SystemTime},
};
/// Active input and render work completed by a native window frame.
#[derive(Clone, Debug)]
pub struct NativeFrameTiming {
    /// Start of the first measured task (wall-clock attribution only).
    pub start: SystemTime,
    /// Sum of active input/render work, excluding gaps between tasks.
    pub duration: Duration,
    /// Sum of task time exceeding the long-task budget of 50ms.
    pub blocking: Duration,
    /// Native input/render task count. These are not JavaScript scripts.
    pub tasks: u64,
    /// Stable route identifier supplied by the application, without user data.
    pub route: Option<String>,
    /// Function responsible for the longest measured task.
    pub function: &'static str,
    /// The longest task's native phase.
    pub invoker: &'static str,
}
#[derive(Default)]
struct Accumulator {
    start: Option<SystemTime>,
    duration: Duration,
    blocking: Duration,
    tasks: u64,
    longest: Duration,
    function: &'static str,
    invoker: &'static str,
}
impl Accumulator {
    fn add(
        &mut self,
        start: SystemTime,
        duration: Duration,
        function: &'static str,
        invoker: &'static str,
    ) {
        self.start.get_or_insert(start);
        self.duration += duration;
        self.blocking += duration.saturating_sub(Duration::from_millis(50));
        self.tasks += 1;
        if duration >= self.longest {
            self.longest = duration;
            self.function = function;
            self.invoker = invoker;
        }
    }
    fn finish(&mut self, route: Option<String>) -> Option<NativeFrameTiming> {
        let old = std::mem::take(self);
        (old.duration >= Duration::from_millis(100)).then(|| NativeFrameTiming {
            start: old.start.unwrap_or_else(SystemTime::now),
            duration: old.duration,
            blocking: old.blocking,
            tasks: old.tasks,
            route,
            function: old.function,
            invoker: old.invoker,
        })
    }
}
struct State {
    enabled: bool,
    callback: Rc<dyn Fn(NativeFrameTiming)>,
    route: Option<String>,
    pending: Accumulator,
    input_depth: usize,
    nested_draw: bool,
    draw_depth: usize,
}
#[derive(Clone)]
pub(crate) struct FrameObserver(Rc<RefCell<State>>);
impl FrameObserver {
    pub fn new(callback: impl Fn(NativeFrameTiming) + 'static) -> Self {
        Self(Rc::new(RefCell::new(State {
            enabled: true,
            callback: Rc::new(callback),
            route: None,
            pending: Accumulator::default(),
            input_depth: 0,
            nested_draw: false,
            draw_depth: 0,
        })))
    }
    pub fn disable(&self) {
        self.0.borrow_mut().enabled = false;
    }
    pub fn complete(&self) {
        let ready = {
            let mut state = self.0.borrow_mut();
            if !state.enabled {
                return;
            }
            if state.input_depth > 0 || state.draw_depth > 0 {
                return;
            }
            let route = state.route.clone();
            state
                .pending
                .finish(route)
                .map(|timing| (state.callback.clone(), timing))
        };
        if let Some((callback, timing)) = ready {
            callback(timing)
        }
    }
    pub fn route(&self, route: Option<&str>) {
        let mut state = self.0.borrow_mut();
        if state.route.as_deref() != route {
            state.route = route.map(str::to_owned);
        }
    }
    pub fn input(&self) -> FrameScope {
        self.0.borrow_mut().input_depth += 1;
        FrameScope {
            observer: self.clone(),
            start: SystemTime::now(),
            clock: Instant::now(),
            draw: false,
        }
    }
    pub fn draw(&self) -> FrameScope {
        self.0.borrow_mut().draw_depth += 1;
        FrameScope {
            observer: self.clone(),
            start: SystemTime::now(),
            clock: Instant::now(),
            draw: true,
        }
    }
}
pub(crate) struct FrameScope {
    observer: FrameObserver,
    start: SystemTime,
    clock: Instant,
    draw: bool,
}
impl Drop for FrameScope {
    fn drop(&mut self) {
        let elapsed = self.clock.elapsed();
        let ready = {
            let mut state = self.observer.0.borrow_mut();
            if !state.enabled {
                return;
            }
            if self.draw {
                state.draw_depth -= 1;
                if state.draw_depth > 0 {
                    return;
                }
                if state.input_depth > 0 {
                    state.nested_draw = true;
                    return;
                }
                state
                    .pending
                    .add(self.start, elapsed, "gpui::Window::draw", "render");
            } else {
                state.input_depth -= 1;
                if state.input_depth > 0 {
                    return;
                }
                state
                    .pending
                    .add(self.start, elapsed, "gpui::Window::dispatch_event", "input");
                if !std::mem::take(&mut state.nested_draw) {
                    return;
                }
            }
            let route = state.route.clone();
            state
                .pending
                .finish(route)
                .map(|timing| (state.callback.clone(), timing))
        };
        // Never run application code while retaining the observer borrow.
        if let Some((callback, timing)) = ready {
            callback(timing)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn threshold_and_blocking_exclude_idle_and_reset_each_frame() {
        let mut v = Accumulator::default();
        let start = SystemTime::UNIX_EPOCH;
        v.add(start, Duration::from_millis(49), "input", "input");
        v.add(
            start + Duration::from_secs(600),
            Duration::from_millis(50),
            "draw",
            "render",
        );
        assert!(v.finish(None).is_none());
        v.add(start, Duration::from_millis(30), "input", "input");
        v.add(
            start + Duration::from_secs(600),
            Duration::from_millis(70),
            "draw",
            "render",
        );
        let t = v.finish(Some("/chat/$sessionId".into())).unwrap();
        assert_eq!(t.duration, Duration::from_millis(100));
        assert_eq!(t.blocking, Duration::from_millis(20));
        assert_eq!(t.function, "draw");
        assert_eq!(t.tasks, 2);
        assert!(v.finish(None).is_none());
    }
    #[::core::prelude::v1::test]
    fn nested_input_draw_is_not_double_counted() {
        let seen = Rc::new(RefCell::new(vec![]));
        let capture = seen.clone();
        let observer = FrameObserver::new(move |t| capture.borrow_mut().push(t));
        let mut input = observer.input();
        input.clock = Instant::now() - Duration::from_millis(120);
        {
            let mut draw = observer.draw();
            draw.clock = Instant::now() - Duration::from_millis(80);
        }
        drop(input);
        let events = seen.borrow();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].tasks, 1);
        assert!(events[0].duration < Duration::from_millis(180));
    }
    #[::core::prelude::v1::test]
    fn disconnect_suppresses_an_already_active_scope() {
        let count = Rc::new(RefCell::new(0));
        let saved = count.clone();
        let observer = FrameObserver::new(move |_| *saved.borrow_mut() += 1);
        let mut draw = observer.draw();
        draw.clock = Instant::now() - Duration::from_millis(150);
        observer.disable();
        drop(draw);
        observer.complete();
        assert_eq!(*count.borrow(), 0);
    }
}
