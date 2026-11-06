//! Source: src/main/index.ts::syncTrafficLight. Native window controls retain
//! their physical size while renderer geometry scales with the user's zoom.
use crate::layout::LayoutTokens;
use gpui::Window;

pub fn position(layout: LayoutTokens) -> (f32, f32) {
    let icon_center = layout.shell.stage_inset
        + layout.composer.border
        + layout.sidebar.surface_inset
        + layout.sidebar.content_inset
        + layout.sidebar.icon / 2.;
    (
        (icon_center - 6.).round(),
        (layout.shell.chrome_top + layout.control.height / 2. - 7.).floor(),
    )
}

#[cfg(target_os = "macos")]
pub fn sync(window: &Window, layout: LayoutTokens) {
    use core_graphics::geometry::CGRect;
    use objc::runtime::Object;
    use objc::{msg_send, sel, sel_impl};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if window.is_fullscreen() {
        return;
    }
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    let (x, y) = position(layout);
    // AppKit is only touched on the GPUI main thread, while rendering the same
    // window whose raw view handle is borrowed above. No native object retained.
    unsafe {
        let view = handle.ns_view.as_ptr() as *mut Object;
        let native: *mut Object = msg_send![view, window];
        if native.is_null() {
            return;
        }
        let frame: CGRect = msg_send![native, frame];
        let content: CGRect = msg_send![native, contentLayoutRect];
        let titlebar_height = frame.size.height - content.size.height;
        let buttons: [*mut Object; 3] = [
            msg_send![native,standardWindowButton:0usize],
            msg_send![native,standardWindowButton:1usize],
            msg_send![native,standardWindowButton:2usize],
        ];
        if buttons.iter().any(|p| p.is_null()) {
            return;
        }
        let frames: [CGRect; 3] = [
            msg_send![buttons[0], frame],
            msg_send![buttons[1], frame],
            msg_send![buttons[2], frame],
        ];
        let spacing = frames[1].origin.x - frames[0].origin.x;
        for (index, button) in buttons.into_iter().enumerate() {
            let mut next = frames[index];
            next.origin.x = f64::from(x) + index as f64 * spacing;
            next.origin.y = titlebar_height - f64::from(y) - next.size.height;
            if (next.origin.x - frames[index].origin.x).abs() > 0.01
                || (next.origin.y - frames[index].origin.y).abs() > 0.01
            {
                let _: () = msg_send![button,setFrame:next];
            }
        }
    }
}
#[cfg(not(target_os = "macos"))]
pub fn sync(_: &Window, _: LayoutTokens) {}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;
    #[test]
    fn matches_original_native_zoom_equations() {
        let l = LayoutTokens::new(Theme::new(false), 1.);
        assert_eq!(position(l), (23., 19.));
        let zoomed = LayoutTokens::new(Theme::new(false), 1.15);
        assert_eq!(position(zoomed), (27., 22.));
        assert_eq!(zoomed.shell.chrome_anchor, 94.5);
    }
}
