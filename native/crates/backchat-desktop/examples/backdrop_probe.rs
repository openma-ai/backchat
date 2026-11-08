use gpui::*;
use std::time::{Duration, Instant};
struct Probe {
    phase: usize,
}
impl Render for Probe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let phase = self.phase;
        div()
            .relative()
            .size_full()
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        w.paint_layer(b, |w| {
                            let half = size(b.size.width / 2., b.size.height / 2.);
                            for (x, y, white) in [
                                (0., 0., phase == 1),
                                (1., 0., phase != 1),
                                (0., 1., phase != 1),
                                (1., 1., phase == 1),
                            ] {
                                w.paint_quad(fill(
                                    Bounds::new(
                                        b.origin + point(half.width * x, half.height * y),
                                        half,
                                    ),
                                    if white { rgb(0xffffff) } else { rgb(0) },
                                ));
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .size_full()
                    .opacity(if phase == 3 { 0.5 } else { 1. })
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |b, _, w, _| {
                                if phase != 2 {
                                    let clip = Bounds::new(
                                        b.origin + point(px(40.), px(40.)),
                                        b.size - size(px(80.), px(80.)),
                                    );
                                    w.paint_layer(b, |w| {
                                        w.paint_backdrop_filter(
                                            clip,
                                            px(4.),
                                            rgba(0x0000001a).into(),
                                        )
                                    });
                                }
                            },
                        )
                        .size_full(),
                    ),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        w.paint_quad(fill(
                            Bounds::new(
                                b.origin + point(b.size.width * 0.45, b.size.height * 0.45),
                                size(b.size.width * 0.1, b.size.height * 0.1),
                            ),
                            rgb(0xff0000),
                        ));
                    },
                )
                .absolute()
                .size_full(),
            )
    }
}
fn main() {
    Application::new().run(|cx|{
 let h=cx.open_window(WindowOptions{window_bounds:Some(WindowBounds::Windowed(Bounds::new(point(px(80.),px(60.)),size(px(1280.),px(800.))))),titlebar:Some(TitlebarOptions{title:Some("Backchat Backdrop Probe".into()),appears_transparent:true,..Default::default()}),..Default::default()},|_,cx|cx.new(|_|Probe{phase:0})).unwrap();
 cx.spawn(async move|cx|{let started=Instant::now();let mut reported=usize::MAX;for _ in 0..600{cx.background_executor().timer(Duration::from_millis(35)).await;let phase=(started.elapsed().as_secs()/4).min(3)as usize;
 h.update(cx,|v,_,cx|{if v.phase!=phase{v.phase=phase;cx.notify()}}).unwrap();
 let any:AnyWindowHandle=h.into();any.update(cx,|_,w,cx|{w.draw(cx).clear();w.present();if reported!=phase{println!("{}",serde_json::json!({"phase":phase,"width":f32::from(w.viewport_size().width),"height":f32::from(w.viewport_size().height),"scale":w.scale_factor()}));reported=phase;}}).unwrap();}cx.update(|cx|cx.quit()).unwrap();}).detach();
});
}
