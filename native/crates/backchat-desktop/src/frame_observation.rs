//! Native counterpart of renderer traceLongFrames; no idle-time sampling timer.
use gpui::Window;
use std::path::Path;
pub(crate) fn install(root: &Path, window: &mut Window) {
    let telemetry = backchat_core::telemetry::Telemetry::shared(root, env!("CARGO_PKG_VERSION"));
    window.on_frame_observed(move |frame| {
        telemetry.native_frame(
            frame.start,
            frame.duration,
            frame.blocking,
            frame.tasks,
            frame.route.as_deref(),
            frame.function,
            frame.invoker,
        )
    });
}
pub(crate) fn route(window: &mut Window, route: Option<&str>) {
    window.set_frame_observer_route(route);
}

#[cfg(test)]
#[path = "../../../vendor/gpui/src/frame_observation.rs"]
mod observer_contract;
