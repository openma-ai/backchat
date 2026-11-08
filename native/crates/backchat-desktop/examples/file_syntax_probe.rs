//! Native file renderer verification using production syntax and selection components.
#[path="../src/accessibility.rs"] mod accessibility;
#[path="../src/selection.rs"] mod selection;
#[path="../src/theme.rs"] mod theme;
#[path="../src/layout.rs"] mod layout;
#[path="../src/syntax.rs"] mod syntax;
use gpui::{prelude::*,*};
const SOURCE:&str="const pattern = /\\d+/giu;\n\t// 中文 🚀\nlet n: number = 42;\n/* multiline\n   comment */\nconst template = `hello ${n + 1}`;\nconst long = 'A long source line keeps its line-number gutter visible during horizontal scrolling: 0123456789abcdef';\n";
struct Probe{dark:bool,scroll:ScrollHandle,ax:accessibility::Accessibility}
impl Render for Probe {
 fn render(&mut self,w:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
  self.ax.begin_frame(w,cx);let t=theme::Theme::new(self.dark);
  div().size_full().bg(t.bg).p(px(20.)).child(div().id("file-preview").w(px(600.)).h(px(460.)).overflow_scroll().track_scroll(&self.scroll).child(syntax::render_code_numbered(SOURCE,"typescript",t,true)))
 }
}
fn main(){syntax::prepare(SOURCE,"typescript");Application::new().run(|cx|{
 let handle=cx.open_window(WindowOptions{window_bounds:Some(WindowBounds::Windowed(Bounds::new(point(px(140.),px(100.)),size(px(640.),px(520.))))),titlebar:Some(TitlebarOptions{title:Some("Backchat File Syntax Probe".into()),..Default::default()}),..Default::default()},|w,cx|{
  let ax=accessibility::Accessibility::new(w,cx);cx.new(|_|Probe{dark:false,scroll:ScrollHandle::new(),ax})
 }).unwrap();
 cx.spawn(async move|cx|{for index in 0..400 {cx.background_executor().timer(std::time::Duration::from_millis(35)).await;handle.update(cx,|view,w,cx|{
  if index==140{view.dark=true;cx.notify()}
  if index==240{view.scroll.set_offset(point(px(-250.),px(0.)));cx.notify()}
  if [20,150,250].contains(&index){let mut f=font("Menlo");f.features=FontFeatures(std::sync::Arc::new(vec![("liga".into(),0),("calt".into(),0)]));let widths=["0","\t","    ","\t// 中文 🚀"].map(|s|{let line=w.text_system().shape_line(s.into(),px(12.),&[TextRun{len:s.len(),font:f.clone(),font_size:None,letter_spacing:px(0.),color:theme::Theme::new(view.dark).fg,background_color:None,underline:None,strikethrough:None,inline_box:None}],None);(s,f32::from(line.width))});println!("{}",serde_json::json!({"frame":index,"dark":view.dark,"scroll":{ "x":f32::from(view.scroll.offset().x),"y":f32::from(view.scroll.offset().y)},"rawNativeWidths":widths,"layout":syntax::layout_snapshot(SOURCE,"typescript",theme::Theme::new(view.dark),w)}));}
 }).unwrap();let any:AnyWindowHandle=handle.into();any.update(cx,|_,w,cx|{w.draw(cx).clear();w.present();}).unwrap();}cx.update(|cx|cx.quit()).unwrap();}).detach();
});}
