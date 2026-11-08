use gpui::*;
struct Probe;
impl Render for Probe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
fn main() {
    Application::new().run(|cx|{cx.open_window(WindowOptions::default(),|w,cx|{for family in [".AppleSystemUIFont",".AppleSystemUIFontMonospaced"]{for size in [13.,14.]{for weight in [400.,430.,500.,600.]{for text in ["const value = 42; Wiii","iiiiWWWW","你好，验证原生输入"]{let mut font=font(family);font.weight=FontWeight(weight);let run=TextRun{ inline_box: None, font_size: None,letter_spacing:px(0.),len:text.len(),font,color:rgb(0).into(),background_color:None,underline:None,strikethrough:None};let line=w.text_system().shape_line(text.into(),px(size),&[run],None);println!("{}",serde_json::json!({"family":family,"size":size,"weight":weight,"text":text,"width":f32::from(line.width)}));}}}}cx.new(|_|Probe)}).unwrap();cx.quit();});
}
