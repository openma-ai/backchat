use gpui::*;
struct Probe;
impl Render for Probe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { div() }
}
fn run(text:&str,weight:f32,spacing:f32)->TextRun {
    let mut font=font(".AppleSystemUIFont");font.weight=FontWeight(weight);
    TextRun {inline_box:None,font_size:None,letter_spacing:px(spacing),len:text.len(),font,color:rgb(0).into(),background_color:None,underline:None,strikethrough:None}
}
fn main() {
    Application::new().run(|cx| {
        cx.open_window(WindowOptions::default(), |w,cx| {
            for size in [11.,12.,13.,14.,24.] {
                for weight in [400.,430.,500.,600.] {
                    for spacing in [0.,-0.28] {
                        for text in ["Back to app","Tasks","Turns","Tools","Activity","Refresh","Open Settings → Agents to choose one.","Improve what I have"] {
                            let line=w.text_system().shape_line(text.into(),px(size),&[run(text,weight,spacing)],None);
                            println!("{}",serde_json::json!({"size":size,"spacing":spacing,"weight":weight,"text":text,"width":f32::from(line.width)}));
                        }
                    }
                }
            }
            let line=w.text_system().shape_line("AVTasksoffice".into(),px(14.),&[run("AV",430.,-0.28),run("Tasks",430.,0.),run("office",430.,-0.28)],None);
            println!("{}",serde_json::json!({"mixed":true,"text":"AVTasksoffice","width":f32::from(line.width),"positions":([0,2,7,13].map(|i|f32::from(line.x_for_index(i))))}));
            cx.new(|_|Probe)
        }).unwrap();
        cx.quit();
    });
}
