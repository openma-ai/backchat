//! Isolated native performance instrumentation probe; deliberately slow fixture work.
use gpui::{prelude::*, *};
use std::{path::PathBuf, time::Duration};
#[path = "../src/native_testing.rs"]
mod native_testing;
struct Fixture {
    render_once: bool,
    clicks: usize,
}
impl Render for Fixture {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.render_once) {
            std::thread::sleep(Duration::from_millis(140));
        }
        div()
            .size_full()
            .bg(rgb(0x1c1c1c))
            .text_color(rgb(0xffffff))
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .child("Native frame observation fixture")
            .child(
                div()
                    .id("slow-input")
                    .h(px(60.))
                    .w_full()
                    .bg(rgb(0x444444))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(format!("Run measured input ({})", self.clicks))
                    .on_click(cx.listener(|s, _, _, cx| {
                        std::thread::sleep(Duration::from_millis(140));
                        s.clicks += 1;
                        cx.notify();
                    })),
            )
    }
}
fn main() -> anyhow::Result<()> {
    let root = PathBuf::from(
        std::env::var_os("BACKCHAT_HOME")
            .ok_or_else(|| anyhow::anyhow!("isolated root required"))?,
    );
    anyhow::ensure!(
        std::env::var("BACKCHAT_TEST_HOOKS").as_deref() == Ok("1"),
        "test gate required"
    );
    let telemetry = backchat_core::telemetry::Telemetry::new(
        &root,
        "fixture",
        serde_json::json!({}),
        serde_json::json!({"enabled":false}),
    );
    let app = Application::new();
    app.run(move |cx| {
        native_testing::install(&root);
        let t = telemetry.clone();
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        size(px(440.), px(240.)),
                        cx,
                    ))),
                    ..Default::default()
                },
                move |w, cx| {
                    w.on_frame_observed(move |f| {
                        t.native_frame(
                            f.start,
                            f.duration,
                            f.blocking,
                            f.tasks,
                            f.route.as_deref(),
                            f.function,
                            f.invoker,
                        )
                    });
                    w.set_frame_observer_route(Some("/chat/$sessionId"));
                    cx.new(|_| Fixture {
                        render_once: true,
                        clicks: 0,
                    })
                },
            )
            .unwrap();
        let window: AnyWindowHandle = window.into();
        let commands = root.clone();
        cx.spawn(async move |cx| {
            for _ in 0..600 {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let path = commands.join("fixture-input.json");
                if let Ok(bytes) = std::fs::read(&path) {
                    let _ = std::fs::remove_file(path);
                    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                        let x = value["x"].as_f64().unwrap_or(200.) as f32;
                        let y = value["y"].as_f64().unwrap_or(96.) as f32;
                        let _ = window.update(cx, |_, w, cx| {
                            w.dispatch_event(
                                PlatformInput::MouseMove(MouseMoveEvent {
                                    position: point(px(x), px(y)),
                                    pressed_button: None,
                                    modifiers: Modifiers::default(),
                                }),
                                cx,
                            );
                            w.dispatch_event(
                                PlatformInput::MouseDown(MouseDownEvent {
                                    button: MouseButton::Left,
                                    position: point(px(x), px(y)),
                                    modifiers: Modifiers::default(),
                                    click_count: 1,
                                    first_mouse: false,
                                }),
                                cx,
                            );
                            w.dispatch_event(
                                PlatformInput::MouseUp(MouseUpEvent {
                                    button: MouseButton::Left,
                                    position: point(px(x), px(y)),
                                    modifiers: Modifiers::default(),
                                    click_count: 1,
                                }),
                                cx,
                            );
                            w.refresh();
                            w.draw(cx).clear();
                            w.present();
                        });
                    }
                }
            }
        })
        .detach();
        cx.activate(true);
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(Duration::from_secs(40))
                .await;
            telemetry.flush();
            let _ = cx.update(|cx| cx.quit());
        })
        .detach();
    });
    Ok(())
}
