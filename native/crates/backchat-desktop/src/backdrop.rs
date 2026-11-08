//! Shared source DialogOverlay material: live 4px blur followed by black 10%.
use gpui::{prelude::*, *};

/// First child of a transparent, positioned modal overlay. Does not add hitboxes.
/// The blur backend currently targets macOS; other platforms retain the tint.
pub fn dialog_backdrop() -> impl IntoElement {
    dialog_backdrop_scaled(1.)
}

pub fn dialog_backdrop_scaled(scale: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| paint_dialog_backdrop_scaled(bounds, scale, window),
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

pub fn paint_dialog_backdrop(bounds: Bounds<Pixels>, window: &mut Window) {
    paint_dialog_backdrop_scaled(bounds, 1., window)
}

fn paint_dialog_backdrop_scaled(bounds: Bounds<Pixels>, scale: f32, window: &mut Window) {
    #[cfg(target_os = "macos")]
    window.paint_backdrop_filter(bounds, px(4. * scale), rgba(0x0000001a).into());
    #[cfg(not(target_os = "macos"))]
    window.paint_quad(fill(bounds, hsla(0., 0., 0., 0.1)));
}

/// Source DialogContent's 1px foreground/10 ring; it does not consume layout.
pub fn dialog_surface_ring(foreground: Hsla, radius: f32) -> impl IntoElement {
    dialog_surface_ring_scaled(foreground, radius, 1.)
}

pub fn dialog_surface_ring_scaled(foreground: Hsla, radius: f32, scale: f32) -> impl IntoElement {
    dialog_surface_ring_border(foreground, radius, scale, 0.)
}

pub fn dialog_surface_ring_border(
    foreground: Hsla,
    radius: f32,
    scale: f32,
    border: f32,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            window.paint_quad(quad(
                bounds.dilate(px(border + scale)),
                px(radius + scale),
                rgba(0),
                px(scale),
                foreground.opacity(0.1),
                BorderStyle::Solid,
            ));
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

/// Text inputs retain :focus-visible after pointer focus in Chromium.
pub fn input_focus_ring(
    focus: FocusHandle,
    color: Hsla,
    radius: f32,
    width: f32,
) -> impl IntoElement {
    canvas(
        move |_, window, _| focus.is_focused(window),
        move |bounds, focused, window, _| {
            if focused {
                window.paint_quad(quad(
                    bounds.dilate(px(width)),
                    px(radius + width),
                    rgba(0),
                    px(width),
                    color,
                    BorderStyle::Solid,
                ));
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

/// Source Button ring-3/ring-ring/50. The caller owns its focus border.
pub fn button_focus_ring(color: Hsla, radius: f32, disabled: bool) -> impl IntoElement {
    button_focus_ring_scaled(color, radius, disabled, 1.)
}

pub fn button_focus_ring_scaled(
    color: Hsla,
    radius: f32,
    disabled: bool,
    scale: f32,
) -> impl IntoElement {
    canvas(
        |_, window, cx| {
            window
                .parent_element_focus_handle(cx)
                .is_some_and(|focus| focus.is_focused(window))
        },
        move |bounds, focused, window, _| {
            if focused && !disabled && crate::accessibility::keyboard_focus_visible(window) {
                // An absolute child uses the parent's padding box, inside its 1px border.
                let bounds = bounds.dilate(px(scale.floor().max(1.)));
                window.paint_quad(quad(
                    bounds.dilate(px(3. * scale)),
                    px(radius + 3. * scale),
                    rgba(0),
                    px(3. * scale),
                    color.opacity(0.5),
                    BorderStyle::Solid,
                ));
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

/// Source auth field has only a focus:border-border-strong change, no ring.
pub fn input_focus_border(
    focus: FocusHandle,
    rest: Hsla,
    focused_color: Hsla,
    radius: f32,
    width: f32,
) -> impl IntoElement {
    canvas(
        move |_, window, _| focus.is_focused(window),
        move |bounds, focused, window, _| {
            window.paint_quad(quad(
                bounds,
                px(radius),
                rgba(0),
                px(width),
                if focused { focused_color } else { rest },
                BorderStyle::Solid,
            ));
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

/// CSS Button paints its background only in the padding box (`bg-clip-padding`).
/// The transparent/focus border is painted by the caller over the dialog surface.
pub fn button_surface(
    theme: crate::theme::Theme,
    radius: f32,
    border: f32,
    primary: bool,
    disabled: bool,
) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let hovered = !disabled && bounds.dilate(px(border)).contains(&window.mouse_position());
            let focused = !disabled
                && crate::accessibility::keyboard_focus_visible(window)
                && window
                    .parent_element_focus_handle(cx)
                    .is_some_and(|f| f.is_focused(window));
            (hovered, focused)
        },
        move |bounds, (hovered, focused), window, _| {
            // Chromium clips the primary's box-shadow knockout to its opaque
            // padding-box background: the ring also remains beneath its border.
            if primary && focused {
                window.paint_quad(quad(
                    bounds.dilate(px(border)),
                    px(radius),
                    rgba(0),
                    px(border),
                    theme.control.focus_ring.opacity(0.5),
                    BorderStyle::Solid,
                ));
            }
            let color = if primary {
                theme.fg.opacity(if hovered { 0.88 } else { 1. })
            } else if hovered {
                theme.panel.opacity(if theme.dark { 0.5 } else { 1. })
            } else {
                rgba(0).into()
            };
            window.paint_quad(quad(
                bounds,
                px((radius - border).max(0.)),
                color,
                px(0.),
                rgba(0),
                BorderStyle::Solid,
            ));
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}
