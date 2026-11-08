//! Source OpenmaStartupLoader geometry and brand-loader-dot CSS animation.
use crate::theme::Theme;
use gpui::{prelude::*, *};
use std::time::Instant;
#[derive(IntoElement)]
struct StartupLoader {
    id: SharedString,
    theme: Theme,
    compact: bool,
    reduced_motion: bool,
}
/// Standard 88×72 (compact 64×52) source loading mark, centered by its parent.
pub fn render(id: impl Into<SharedString>, theme: Theme, compact: bool) -> AnyElement {
    StartupLoader {
        id: id.into(),
        theme,
        compact,
        reduced_motion: reduced_motion(),
    }
    .into_any_element()
}
pub(crate) fn reduced_motion() -> bool {
    #[cfg(target_os = "macos")]
    {
        use objc::{class, msg_send, sel, sel_impl};
        unsafe {
            let workspace: *mut objc::runtime::Object =
                msg_send![class!(NSWorkspace), sharedWorkspace];
            let reduced: bool = msg_send![workspace, accessibilityDisplayShouldReduceMotion];
            reduced
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}
impl RenderOnce for StartupLoader {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let begin =
            window.use_keyed_state(ElementId::Name(self.id.clone()), cx, |_, _| Instant::now());
        let begin = *begin.read(cx);
        let width = if self.compact { 64. } else { 88. };
        let height = if self.compact { 52. } else { 72. };
        let color = self.theme.text.muted;
        let reduced = self.reduced_motion;
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let scale =
                    (f32::from(bounds.size.width) / 548.).min(f32::from(bounds.size.height) / 454.);
                let origin = bounds.origin
                    + point(
                        px((f32::from(bounds.size.width) - 548. * scale) / 2.),
                        px((f32::from(bounds.size.height) - 454. * scale) / 2.),
                    );
                let p =
                    |x: f32, y: f32| origin + point(px((x - 240.) * scale), px((y - 244.) * scale));
                let mut builder = PathBuilder::fill();
                builder.move_to(p(279.0, 363.0));
                builder.line_to(p(346.0, 363.0));
                builder.cubic_bezier_to(p(363.0, 381.0), p(356.0, 363.0), p(363.0, 371.0));
                builder.line_to(p(363.0, 397.0));
                builder.cubic_bezier_to(p(346.0, 414.0), p(363.0, 407.0), p(356.0, 414.0));
                builder.line_to(p(320.0, 414.0));
                builder.cubic_bezier_to(p(308.0, 427.0), p(312.0, 414.0), p(308.0, 419.0));
                builder.line_to(p(308.0, 620.0));
                builder.cubic_bezier_to(p(321.0, 633.0), p(308.0, 628.0), p(313.0, 633.0));
                builder.line_to(p(349.0, 633.0));
                builder.cubic_bezier_to(p(363.0, 648.0), p(357.0, 633.0), p(363.0, 640.0));
                builder.line_to(p(363.0, 665.0));
                builder.cubic_bezier_to(p(345.0, 683.0), p(363.0, 675.0), p(355.0, 683.0));
                builder.line_to(p(279.0, 683.0));
                builder.cubic_bezier_to(p(254.0, 658.0), p(265.0, 683.0), p(254.0, 672.0));
                builder.line_to(p(254.0, 388.0));
                builder.cubic_bezier_to(p(279.0, 363.0), p(254.0, 374.0), p(265.0, 363.0));
                builder.close();
                if let Ok(path) = builder.build() {
                    window.paint_path(path, color);
                }
                let mut builder = PathBuilder::fill();
                builder.move_to(p(748.0, 363.0));
                builder.line_to(p(681.0, 363.0));
                builder.cubic_bezier_to(p(666.0, 381.0), p(671.0, 363.0), p(666.0, 371.0));
                builder.line_to(p(666.0, 397.0));
                builder.cubic_bezier_to(p(683.0, 414.0), p(666.0, 407.0), p(673.0, 414.0));
                builder.line_to(p(708.0, 414.0));
                builder.cubic_bezier_to(p(720.0, 427.0), p(716.0, 414.0), p(720.0, 419.0));
                builder.line_to(p(720.0, 620.0));
                builder.cubic_bezier_to(p(707.0, 633.0), p(720.0, 628.0), p(715.0, 633.0));
                builder.line_to(p(680.0, 633.0));
                builder.cubic_bezier_to(p(666.0, 648.0), p(671.0, 633.0), p(666.0, 640.0));
                builder.line_to(p(666.0, 665.0));
                builder.cubic_bezier_to(p(684.0, 683.0), p(666.0, 675.0), p(674.0, 683.0));
                builder.line_to(p(748.0, 683.0));
                builder.cubic_bezier_to(p(773.0, 658.0), p(762.0, 683.0), p(773.0, 672.0));
                builder.line_to(p(773.0, 388.0));
                builder.cubic_bezier_to(p(748.0, 363.0), p(773.0, 374.0), p(762.0, 363.0));
                builder.close();
                if let Ok(path) = builder.build() {
                    window.paint_path(path, color);
                }
                let mut builder = PathBuilder::fill();
                builder.move_to(p(500.0, 258.0));
                builder.cubic_bezier_to(p(488.0, 264.0), p(496.0, 258.0), p(491.0, 260.0));
                builder.cubic_bezier_to(p(485.0, 275.0), p(486.0, 267.0), p(485.0, 271.0));
                builder.line_to(p(485.0, 343.0));
                builder.cubic_bezier_to(p(499.0, 357.0), p(485.0, 351.0), p(491.0, 357.0));
                builder.line_to(p(575.0, 357.0));
                builder.cubic_bezier_to(p(581.0, 342.0), p(583.0, 357.0), p(587.0, 348.0));
                builder.line_to(p(507.0, 264.0));
                builder.cubic_bezier_to(p(500.0, 258.0), p(505.0, 261.0), p(503.0, 258.0));
                builder.close();
                if let Ok(path) = builder.build() {
                    window.paint_path(path, color);
                }
                let elapsed = begin.elapsed().as_secs_f32() * 1000.;
                for (index, x) in [465., 535., 605.].into_iter().enumerate() {
                    let (opacity, translation) = pulse(elapsed, index, reduced);
                    let center = p(x, 520. + translation);
                    let radius = px(17. * scale);
                    let mut dot = fill(
                        Bounds::new(
                            center - point(radius, radius),
                            size(radius * 2., radius * 2.),
                        ),
                        color.opacity(opacity),
                    );
                    dot.corner_radii = radius.into();
                    window.paint_quad(dot);
                }
                if !reduced {
                    window.request_animation_frame();
                }
            },
        )
        .w(px(width))
        .h(px(height))
        .flex_shrink_0()
    }
}
/// CSS keyframe timing: 1200ms, delays 0/180/360ms, ease(.32,.72,0,1).
fn pulse(elapsed_ms: f32, index: usize, reduced: bool) -> (f32, f32) {
    if reduced {
        return (0.6, 0.);
    }
    let elapsed = elapsed_ms - index as f32 * 180.;
    if elapsed < 0. {
        return (1., 0.);
    }
    let phase = (elapsed % 1200.) / 1200.;
    let fraction = if phase <= 0.5 {
        ease(phase * 2.)
    } else {
        1. - ease((phase - 0.5) * 2.)
    };
    (0.25 + 0.75 * fraction, -fraction)
}
fn ease(x: f32) -> f32 {
    if x <= 0. {
        return 0.;
    }
    if x >= 1. {
        return 1.;
    }
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..20 {
        let t = (lo + hi) / 2.;
        let px = 3. * (1. - t) * (1. - t) * t * 0.32 + t * t * t;
        if px < x { lo = t } else { hi = t }
    }
    let t = (lo + hi) / 2.;
    3. * (1. - t) * (1. - t) * t * 0.72 + 3. * (1. - t) * t * t + t * t * t
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn source_keyframes_and_reduced_motion() {
        assert_eq!(pulse(0., 0, false), (0.25, 0.));
        assert_eq!(pulse(600., 0, false), (1., -1.));
        assert_eq!(pulse(1200., 0, false), (0.25, 0.));
        assert_eq!(pulse(0., 1, false), (1., 0.));
        assert_eq!(pulse(780., 1, false), (1., -1.));
        for t in [0., 180., 500., 1200.] {
            assert_eq!(pulse(t, 2, true), (0.6, 0.));
        }
    }
}

#[cfg(test)]
mod original_animation_tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn all_original_electron_animation_samples_match() {
        let rows: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../tests/fixtures/startup-loader-original.json"
        ))
        .unwrap();
        for row in rows {
            let time = row["time"].as_f64().unwrap() as f32;
            for (index, dot) in row["dots"].as_array().unwrap().iter().enumerate() {
                let (opacity, translation) = pulse(time, index, false);
                let expected = dot["opacity"].as_f64().unwrap() as f32;
                assert!(
                    (opacity - expected).abs() < 0.0002,
                    "time {time} dot {index}: opacity {opacity} expected {expected}"
                );
                let transform = dot["transform"].as_str().unwrap();
                if transform != "none" {
                    let expected = transform
                        .trim_start_matches("matrix(")
                        .trim_end_matches(')')
                        .split(',')
                        .last()
                        .unwrap()
                        .trim()
                        .parse::<f32>()
                        .unwrap();
                    assert!(
                        (translation - expected).abs() < 0.0002,
                        "time {time} dot {index}: translate {translation} expected {expected}"
                    );
                }
            }
        }
    }
}
