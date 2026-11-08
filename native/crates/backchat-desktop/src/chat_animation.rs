//! Native equivalents of ShimmerText and chat-ui's disclosure/load indicators.
//! Timings are captured from the installed original CSS in original-chat-animations.json.
use crate::{accessibility, startup_loader, theme::Theme};
use gpui::{prelude::*, *};
use std::time::Instant;

/// Source ShimmerText; the surrounding row retains its inherited font weight.
pub fn shimmer(
    id: impl Into<SharedString>,
    text: impl Into<SharedString>,
    theme: Theme,
    font_size: f32,
    line_height: f32,
) -> AnyElement {
    Shimmer {
        id: id.into(),
        text: text.into(),
        theme,
        font_size,
        line_height,
        status: false,
    }
    .into_any_element()
}
/// Composer's pending probe label is a polite live status, unlike ordinary text.
pub fn shimmer_status(
    id: impl Into<SharedString>,
    text: impl Into<SharedString>,
    theme: Theme,
    font_size: f32,
    line_height: f32,
) -> AnyElement {
    Shimmer {
        id: id.into(),
        text: text.into(),
        theme,
        font_size,
        line_height,
        status: true,
    }
    .into_any_element()
}
#[derive(IntoElement)]
struct Shimmer {
    id: SharedString,
    text: SharedString,
    theme: Theme,
    font_size: f32,
    line_height: f32,
    status: bool,
}
impl RenderOnce for Shimmer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let reduced = startup_loader::reduced_motion();
        let begin =
            window.use_keyed_state(ElementId::Name(self.id.clone()), cx, |_, _| Instant::now());
        let begin = *begin.read(cx);
        let mut style = window.text_style();
        style.color = if reduced {
            self.theme.muted
        } else {
            self.theme.subtle
        };
        let text: SharedString = self.text.replace(['\n', '\r'], " ").into();
        let run = style.to_run(text.len());
        let line =
            window
                .text_system()
                .shape_line(text.clone(), px(self.font_size), &[run.clone()], None);
        let width = line.width.ceil();
        let key = format!("shimmer:{}", self.id);
        let status = self.status;
        let height = px(self.line_height);
        let font_size = px(self.font_size);
        canvas(
            move |bounds, window, cx| {
                // CSS text-overflow:ellipsis clips to the available parent width, while
                // the gradient still spans the visible element's background box.
                let line = if line.width > bounds.size.width {
                    let ellipsis: SharedString = "…".into();
                    let ellipsis_run = TextRun {
                        len: ellipsis.len(),
                        ..run.clone()
                    };
                    let ellipsis_width = window
                        .text_system()
                        .shape_line(ellipsis, font_size, &[ellipsis_run], None)
                        .width;
                    let limit = (bounds.size.width - ellipsis_width).max(px(0.));
                    let index = line.closest_index_for_x(limit).min(text.len());
                    let index = text
                        .char_indices()
                        .map(|(i, _)| i)
                        .chain(std::iter::once(text.len()))
                        .take_while(|i| *i <= index)
                        .last()
                        .unwrap_or(0);
                    let shortened: SharedString = format!("{}…", &text[..index]).into();
                    window.text_system().shape_line(
                        shortened.clone(),
                        font_size,
                        &[TextRun {
                            len: shortened.len(),
                            ..run.clone()
                        }],
                        None,
                    )
                } else {
                    line.clone()
                };
                let mut node = accesskit::Node::new(if status {
                    accesskit::Role::Status
                } else {
                    accesskit::Role::Label
                });
                node.set_label(text.to_string());
                node.set_bounds(accessibility::rect(bounds));
                if status {
                    node.set_live(accesskit::Live::Polite);
                }
                accessibility::register(key.clone(), node, false, None, window);
                let _ = cx;
                line
            },
            move |bounds, line, window, cx| {
                if reduced {
                    let _ = line.paint(bounds.origin, height, window, cx);
                } else {
                    let (center, half_width) = shimmer_geometry(
                        begin.elapsed().as_secs_f32() * 1000.,
                        f32::from(bounds.size.width),
                    );
                    window.with_text_mask_gradient(
                        TextMaskGradient {
                            color: self.theme.fg,
                            center: bounds.left() + px(center),
                            half_width: px(half_width),
                        },
                        |window| {
                            let _ = line.paint(bounds.origin, height, window, cx);
                        },
                    );
                    window.request_animation_frame();
                }
            },
        )
        .w(width)
        .max_w_full()
        .min_w_0()
        .h(height)
        .overflow_hidden()
    }
}
/// Center and half-width of the original 240% wide 35/50/65% gradient.
fn shimmer_geometry(milliseconds: f32, width: f32) -> (f32, f32) {
    let position = 1.2 - 1.4 * (milliseconds.rem_euclid(1600.) / 1600.);
    ((1. - 2.4) * width * position + 1.2 * width, 0.36 * width)
}

/// Original animate-pulse wrapper for a running tool's leading indicator.
pub fn pulse(id: impl Into<SharedString>, element: AnyElement) -> AnyElement {
    Pulse {
        id: id.into(),
        element,
    }
    .into_any_element()
}
#[derive(IntoElement)]
struct Pulse {
    id: SharedString,
    element: AnyElement,
}
impl RenderOnce for Pulse {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let reduced = startup_loader::reduced_motion();
        let begin =
            window.use_keyed_state(ElementId::Name(self.id.clone()), cx, |_, _| Instant::now());
        let opacity = pulse_opacity(begin.read(cx).elapsed().as_secs_f32() * 1000., reduced);
        div()
            .relative()
            .flex()
            .opacity(opacity)
            .child(self.element)
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        if !reduced {
                            window.request_animation_frame()
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
    }
}
fn pulse_opacity(milliseconds: f32, reduced: bool) -> f32 {
    if reduced {
        return 1.;
    }
    let phase = milliseconds.rem_euclid(2000.) / 1000.;
    if phase < 1. {
        1. - 0.5 * bezier(phase, 0.4, 0.6)
    } else {
        0.5 + 0.5 * bezier(phase - 1., 0.4, 0.6)
    }
}
/// The chevron reserves the original 20px slot around its 16px SVG.
/// Its parent owns collapsed-row hover/focus visibility and foreground color.
pub fn chevron(id: impl Into<SharedString>, open: bool, color: Hsla) -> Div {
    div()
        .size(px(20.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(AnimatedIcon {
            id: id.into(),
            kind: IconKind::Chevron(open),
            color,
            size: 16.,
        })
}
/// Nested process row: hidden while collapsed except pointer hover or keyboard focus.
pub fn activity_chevron(
    id: impl Into<SharedString>,
    control_key: impl Into<String>,
    open: bool,
    theme: Theme,
) -> AnyElement {
    ActivityChevron {
        id: id.into(),
        control_key: control_key.into(),
        open,
        theme,
        nested: true,
    }
    .into_any_element()
}
/// The process header keeps its chevron visible; disabled hover is excluded by its control node.
pub fn process_chevron(
    id: impl Into<SharedString>,
    control_key: impl Into<String>,
    open: bool,
    theme: Theme,
) -> AnyElement {
    ActivityChevron {
        id: id.into(),
        control_key: control_key.into(),
        open,
        theme,
        nested: false,
    }
    .into_any_element()
}
#[derive(IntoElement)]
struct ActivityChevron {
    id: SharedString,
    control_key: String,
    open: bool,
    theme: Theme,
    nested: bool,
}
impl RenderOnce for ActivityChevron {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(ElementId::Name(self.id.clone()), cx, |_, _| {
            Rotation::new(if self.open { 90. } else { 0. })
        });
        let reduced = startup_loader::reduced_motion();
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let active =
                    accessibility::control_hovered_or_focus_visible(&self.control_key, window);
                let hovered = accessibility::control_hovered(&self.control_key, window);
                let now = Instant::now();
                let (degrees, running) = state.update(cx, |r, _| {
                    r.set(if self.open { 90. } else { 0. }, now, reduced);
                    (r.value(now), r.running(now))
                });
                if !self.nested || self.open || active {
                    let color = if hovered {
                        self.theme.fg
                    } else {
                        self.theme.subtle
                    };
                    let center = bounds.center();
                    let scale = window.scale_factor();
                    let transform = TransformationMatrix::unit()
                        .translate(center.scale(scale))
                        .rotate(Radians(degrees.to_radians()))
                        .translate(point(-center.x, -center.y).scale(scale));
                    let icon_bounds =
                        Bounds::new(center - point(px(8.), px(8.)), size(px(16.), px(16.)));
                    let _ = window.paint_svg(
                        icon_bounds,
                        "disclosure-chevron.svg".into(),
                        transform,
                        color,
                        cx,
                    );
                }
                if running {
                    window.request_animation_frame()
                }
            },
        )
        .size(px(20.))
        .flex_shrink_0()
    }
}
/// Original standardized Loader2Icon, 14px unless its caller scales the row.
pub fn spinner(id: impl Into<SharedString>, color: Hsla, size: f32) -> AnyElement {
    AnimatedIcon {
        id: id.into(),
        kind: IconKind::Spinner,
        color,
        size,
    }
    .into_any_element()
}
#[derive(Clone, Copy)]
enum IconKind {
    Chevron(bool),
    Spinner,
}
#[derive(IntoElement)]
struct AnimatedIcon {
    id: SharedString,
    kind: IconKind,
    color: Hsla,
    size: f32,
}
#[derive(Clone, Copy)]
struct Rotation {
    start: Instant,
    from: f32,
    to: f32,
    duration: f32,
    reverse_start: f32,
    factor: f32,
}
impl Rotation {
    fn new(value: f32) -> Self {
        Self {
            start: Instant::now(),
            from: value,
            to: value,
            duration: 0.,
            reverse_start: value,
            factor: 1.,
        }
    }
    fn value(&self, now: Instant) -> f32 {
        let t = if self.duration <= 0. {
            1.
        } else {
            now.duration_since(self.start).as_secs_f32() * 1000. / self.duration
        };
        self.from + (self.to - self.from) * ease(t)
    }
    fn set(&mut self, to: f32, now: Instant, reduced: bool) {
        if self.to == to {
            if reduced {
                self.from = to;
                self.duration = 0.;
            }
            return;
        }
        let current = self.value(now);
        let progress = if self.duration <= 0. {
            1.
        } else {
            ease(now.duration_since(self.start).as_secs_f32() * 1000. / self.duration)
        };
        let factor = if to == self.reverse_start {
            (progress * self.factor + 1. - self.factor)
                .abs()
                .clamp(0., 1.)
        } else {
            1.
        };
        self.reverse_start = if to == self.reverse_start {
            self.to
        } else {
            current
        };
        self.from = current;
        self.to = to;
        self.factor = factor;
        self.duration = if reduced { 0. } else { 150. * factor };
        self.start = now;
    }
    fn running(&self, now: Instant) -> bool {
        self.from != self.to && now.duration_since(self.start).as_secs_f32() * 1000. < self.duration
    }
}
impl RenderOnce for AnimatedIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let reduced = startup_loader::reduced_motion();
        let initial = match self.kind {
            IconKind::Chevron(open) => {
                if open {
                    90.
                } else {
                    0.
                }
            }
            IconKind::Spinner => 0.,
        };
        let state = window.use_keyed_state(ElementId::Name(self.id.clone()), cx, |_, _| {
            Rotation::new(initial)
        });
        let now = Instant::now();
        let (degrees, running) = state.update(cx, |rotation, _| match self.kind {
            IconKind::Chevron(open) => {
                rotation.set(if open { 90. } else { 0. }, now, reduced);
                (rotation.value(now), rotation.running(now))
            }
            IconKind::Spinner => (
                spinner_degrees(
                    now.duration_since(rotation.start).as_secs_f32() * 1000.,
                    reduced,
                ),
                true,
            ),
        });
        let path = match self.kind {
            IconKind::Chevron(_) => "disclosure-chevron.svg",
            IconKind::Spinner => "loader-circle.svg",
        };
        div()
            .size(px(self.size))
            .flex_shrink_0()
            .child(
                svg()
                    .path(path)
                    .size_full()
                    .text_color(self.color)
                    .with_transformation(Transformation::rotate(Radians(degrees.to_radians()))),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        if running {
                            window.request_animation_frame()
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
    }
}
fn spinner_degrees(milliseconds: f32, reduced: bool) -> f32 {
    milliseconds.rem_euclid(if reduced { 5000. } else { 1000. })
        / if reduced { 5000. } else { 1000. }
        * 360.
}
fn ease(x: f32) -> f32 {
    bezier(x, 0.4, 0.2)
}
fn bezier(x: f32, first: f32, second: f32) -> f32 {
    if x <= 0. {
        return 0.;
    }
    if x >= 1. {
        return 1.;
    }
    let cubic = |t: f32, a: f32, b: f32| {
        3. * (1. - t).powi(2) * t * a + 3. * (1. - t) * t * t * b + t * t * t
    };
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.;
        if cubic(mid, first, second) < x {
            lo = mid
        } else {
            hi = mid
        }
    }
    cubic((lo + hi) / 2., 0., 1.)
}

#[cfg(test)]
mod tests {
    use super::{Rotation, ease, pulse_opacity, shimmer_geometry, spinner_degrees};
    use std::time::Instant;
    #[test]
    fn original_css_animation_samples() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/chat-animations-original.json"
        ))
        .unwrap();
        for (mode, reduced) in [("normal", false), ("reduced", true)] {
            for sample in fixture[mode]["samples"].as_array().unwrap() {
                let time = sample["time"].as_f64().unwrap() as f32;
                let shimmer = &sample["styles"][0];
                if !reduced {
                    let position = shimmer["position"]
                        .as_str()
                        .unwrap()
                        .split('%')
                        .next()
                        .unwrap()
                        .parse::<f32>()
                        .unwrap()
                        / 100.;
                    let expected = (1. - 2.4) * 100. * position + 120.;
                    let (actual, width) = shimmer_geometry(time, 100.);
                    assert!((actual - expected).abs() < 0.001);
                    assert!((width - 36.).abs() < 0.001);
                } else {
                    assert_eq!(shimmer["background"], "none");
                    assert_eq!(shimmer["color"], "rgb(69, 69, 69)");
                }
                let matrix = sample["styles"][1]["transform"]
                    .as_str()
                    .unwrap()
                    .trim_start_matches("matrix(")
                    .trim_end_matches(')')
                    .split(',')
                    .map(|x| x.trim().parse::<f32>().unwrap())
                    .collect::<Vec<_>>();
                let expected_opacity = sample["styles"][2]["opacity"]
                    .as_str()
                    .unwrap()
                    .parse::<f32>()
                    .unwrap();
                assert!((pulse_opacity(time, reduced) - expected_opacity).abs() < 0.00001);
                let radians = spinner_degrees(time, reduced).to_radians();
                assert!((matrix[0] - radians.cos()).abs() < 0.00001);
                assert!((matrix[1] - radians.sin()).abs() < 0.00001);
            }
            for sample in fixture[mode]["rotations"].as_array().unwrap() {
                let time = sample["time"].as_f64().unwrap() as f32;
                let expected = sample["rotate"]
                    .as_str()
                    .unwrap()
                    .trim_end_matches("deg")
                    .parse::<f32>()
                    .unwrap();
                let actual = if reduced {
                    90.
                } else {
                    90. * ease(time / 150.)
                };
                assert!(
                    (actual - expected).abs() < 0.001,
                    "{time}: {actual} != {expected}"
                );
            }
        }
    }
    #[test]
    fn reversing_chevron_keeps_current_angle_and_shortens_transition() {
        let now = Instant::now();
        let mut r = Rotation::new(0.);
        r.set(90., now, false);
        let middle = now + std::time::Duration::from_millis(75);
        let value = r.value(middle);
        r.set(0., middle, false);
        assert!((r.value(middle) - value).abs() < 0.001);
        assert!((r.duration - 150. * ease(0.5)).abs() < 0.001);
        assert_eq!(r.value(middle + std::time::Duration::from_millis(150)), 0.);
    }
}
