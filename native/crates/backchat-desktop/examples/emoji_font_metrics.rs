use gpui::*;
struct Probe;
impl Render for Probe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
fn main() {
    Application::new().run(|cx|{cx.open_window(WindowOptions::default(),|w,cx|{
for family in ["Menlo","source-ui","Apple Color Emoji"] {for size in [9.,10.,10.5,11.,11.5,12.,13.,14.,16.,20.,24.,32.]{for text in ["🦀","👩‍💻","🦀 café","A 🚀 B","©️","🙂","🇨🇳"]{
let run=TextRun{inline_box:None,font_size:None,letter_spacing:px(0.),len:text.len(),font:font(if family=="source-ui"{".AppleSystemUIFont"}else{family}),color:rgb(0).into(),background_color:None,underline:None,strikethrough:None};let line=w.text_system().shape_line(text.into(),px(size),&[run],None);
println!("{}",serde_json::json!({"family":family,"size":size,"text":text,"width":f32::from(line.width),"glyphs":line.runs.iter().map(|r|serde_json::json!({"fontSize":r.font_size.map(f32::from),"glyphs":r.glyphs.iter().map(|g|serde_json::json!({"index":g.index,"x":f32::from(g.position.x),"emoji":g.is_emoji})).collect::<Vec<_>>()})).collect::<Vec<_>>()}));
}}}cx.new(|_|Probe)}).unwrap();cx.quit();});
}
