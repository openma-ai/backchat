use gpui::*;
struct Probe;
impl Render for Probe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
fn main() {
    Application::new().run(|cx| {
  cx.open_window(WindowOptions::default(), |w,cx| {
   for text in ["Hello world", "你好，验证原生输入", "office affine", "👩‍💻 café"] {
    for tracking in [0., -0.28, 1.] {
     let mut font=font(".AppleSystemUIFont"); font.weight=FontWeight(430.);
     let run=TextRun { inline_box: None, font_size: None,len:text.len(),font,color:rgb(0).into(),background_color:None,underline:None,strikethrough:None,letter_spacing:px(tracking)};
     let line=w.text_system().shape_line(text.to_string().into(),px(14.),&[run.clone()],None);
     let wrapped=w.text_system().shape_text(text.to_string().into(),px(14.),&[run],Some(px(65.)),None).unwrap();
     let offsets=text.char_indices().map(|(offset,_)|serde_json::json!({"byte":offset,"x":f32::from(line.x_for_index(offset))})).collect::<Vec<_>>();
     println!("{}",serde_json::json!({"text":text,"tracking":tracking,"width":f32::from(line.width),"offsets":offsets,"wraps":wrapped.iter().map(|l|l.wrap_boundaries.len()).sum::<usize>()}));
    }
   }
   let text="same color different weight";
   let mut regular=font(".AppleSystemUIFont");regular.weight=FontWeight(430.);
   let mut bold=regular.clone();bold.weight=FontWeight(600.);
   let runs=vec![TextRun{ inline_box: None, font_size: None,len:11,font:regular,color:rgb(0).into(),background_color:None,underline:None,strikethrough:None,letter_spacing:px(-0.28)},TextRun{ inline_box: None, font_size: None,len:text.len()-11,font:bold,color:rgb(0).into(),background_color:None,underline:None,strikethrough:None,letter_spacing:px(-0.28)}];
   let a=w.text_system().shape_line(text.into(),px(14.),&runs,None);let b=w.text_system().layout_line(text,px(14.),&runs,None);assert!((f32::from(a.width)-f32::from(b.width)).abs()<0.001);
   cx.new(|_|Probe)
  }).unwrap();
  cx.quit();
 });
}
