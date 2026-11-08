//! Real native GPU fixture for continuous glyph-mask gradients and shared widgets.
#[path="../src/accessibility.rs"] mod accessibility;
#[path="../src/theme.rs"] mod theme;
#[path="../src/assets.rs"] mod assets;
#[path="../src/startup_loader.rs"] mod startup_loader;
#[path="../src/chat_animation.rs"] mod chat_animation;
use gpui::{prelude::*,*};
struct Probe{dark:bool,open:bool,ax:accessibility::Accessibility}
impl Render for Probe {
 fn render(&mut self,w:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
  self.ax.begin_frame(w,cx);let t=theme::Theme::new(self.dark);
  let mut root=div().size_full().bg(t.bg).p(px(24.)).flex().flex_col().gap(px(12.)).font_family(".AppleSystemUIFont").font_weight(FontWeight(430.)).text_size(px(14.)).line_height(px(24.)).text_color(t.fg);
  root=root.child(chat_animation::shimmer_status("live-status","Thinking 中文",t,14.,24.))
   .child(div().id("toggle").flex().items_center().gap(px(6.)).on_click(cx.listener(|s,_,_,cx|{s.open=!s.open;cx.notify()})).child("Disclosure").child(chat_animation::chevron("chevron",self.open,t.subtle)))
   .child(chat_animation::spinner("spin",t.subtle,14.));
  for time in [0.,400.,800.,1200.] {
   let text:SharedString="Thinking 中文".into();let mut f=font(".AppleSystemUIFont");f.weight=FontWeight(430.);
   let run=TextRun{inline_box:None,font_size:None,len:text.len(),font:f,letter_spacing:px(0.),color:t.subtle,background_color:None,underline:None,strikethrough:None};
   let line=w.text_system().shape_line(text,px(14.),&[run],None);let width=line.width;
   root=root.child(div().flex().gap(px(16.)).child(format!("{time:4.0}ms")).child(canvas(|_,_,_|(),move|bounds,_,w,cx|{
    let pos=1.2-1.4*time/1600.;let center=bounds.left()+(width-width*2.4)*pos+width*1.2;
    w.with_text_mask_gradient(TextMaskGradient{color:t.fg,center,half_width:width*0.36},|w|line.paint(bounds.origin,px(24.),w,cx).unwrap());
   }).w(width).h(px(24.))));
  }
  root
 }
}
fn main(){Application::new().with_assets(assets::Assets).run(|cx|{
 let handle=cx.open_window(WindowOptions{window_bounds:Some(WindowBounds::Windowed(Bounds::new(point(px(140.),px(100.)),size(px(400.),px(340.))))),titlebar:Some(TitlebarOptions{title:Some("Backchat Animation Probe".into()),..Default::default()}),..Default::default()},|w,cx|{
  let ax=accessibility::Accessibility::new(w,cx);cx.new(|_|Probe{dark:false,open:false,ax})
 }).unwrap();
 cx.spawn(async move|cx|{let started=std::time::Instant::now();for index in 0..400 {cx.background_executor().timer(std::time::Duration::from_millis(35)).await;handle.update(cx,|view,w,cx|{if index==35{view.open=true;cx.notify()}if started.elapsed().as_secs_f32()>5. && !view.dark{view.dark=true;cx.notify()}}).unwrap();let any:AnyWindowHandle=handle.into();any.update(cx,|_,w,cx|{w.draw(cx).clear();w.present();if index==20{println!("{}",accessibility::test_snapshot(w));}}).unwrap();}cx.update(|cx|cx.quit()).unwrap();}).detach();
});}
