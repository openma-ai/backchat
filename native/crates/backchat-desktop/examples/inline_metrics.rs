use gpui::*;
struct Probe;
impl Render for Probe {fn render(&mut self,_:&mut Window,_:&mut Context<Self>)->impl IntoElement{div()}}
fn run(text:&str,code:bool,boxed:bool)->TextRun {
 let mut f=font(if code{"Menlo"}else{".AppleSystemUIFont"});f.weight=FontWeight(if code{400.}else{430.});
 TextRun {inline_box:boxed.then_some(InlineTextBox{baseline_offset:px(0.),padding_left:px(3.25),padding_right:px(3.25),background_height:px(17.0625),corner_radius:px(4.)}),font_size:code.then_some(px(13.)),len:text.len(),font:f,letter_spacing:px(if code{0.}else{-0.28}),color:rgb(0).into(),background_color:None,underline:None,strikethrough:None}
}
fn main(){Application::new().run(|cx|{cx.open_window(WindowOptions::default(),|w,cx|{
 for (before,code,after) in [("Before ","x<y"," after"),("中 ","👩‍💻café"," 文"),("","only code","")] {
 let text=format!("{before}{code}{after}");let runs=vec![run(before,false,false),run(code,true,true),run(after,false,false)];
 let line=w.text_system().shape_line(text.clone().into(),px(14.),&runs,None);
 let plain=vec![run(before,false,false),run(code,true,false),run(after,false,false)];
 let no_box=w.text_system().shape_line(text.clone().into(),px(14.),&plain,None);
 assert!((f32::from(line.width-no_box.width)-6.5).abs()<0.001);
 assert!((f32::from(line.x_for_index(before.len())-no_box.x_for_index(before.len()))-3.25).abs()<0.001);
 let offsets=text.char_indices().map(|(i,_)|serde_json::json!({"byte":i,"x":f32::from(line.x_for_index(i))})).collect::<Vec<_>>();
 let sizes=line.runs.iter().map(|r|f32::from(r.font_size.unwrap_or(line.font_size))).collect::<Vec<_>>();
 assert!(sizes.contains(&13.));
 let wrapped=w.text_system().shape_text(text.clone().into(),px(14.),&runs,Some(px(65.)),None).unwrap();
 let expected=f32::from(line.x_for_index(0));let point=wrapped[0].position_for_index(0,px(21.)).unwrap();assert!((f32::from(point.x)-expected).abs()<0.001,"leading inset lost by wrapped caret mapping");
 assert_eq!(wrapped[0].index_for_position(point,px(21.)).unwrap_or_else(|i|i),0);

 println!("{}",serde_json::json!({"text":text,"width":f32::from(line.width),"unboxedWidth":f32::from(no_box.width),"sizes":sizes,"offsets":offsets,"wraps":wrapped.iter().map(|l|l.wrap_boundaries.len()).sum::<usize>()}));
 }
 let text="code sample";let full=run(text,true,true);let mut a=full.clone();a.len=3;a.inline_box.as_mut().unwrap().padding_right=px(0.);let mut b=full.clone();b.len=text.len()-3;b.inline_box.as_mut().unwrap().padding_left=px(0.);b.background_color=Some(rgb(0x334455).into());let original=w.text_system().shape_line(text.into(),px(14.),&[full],None);let selected=w.text_system().shape_line(text.into(),px(14.),&[a,b],None);assert!((f32::from(original.width-selected.width)).abs()<0.001,"highlight changed text width");println!("{}",serde_json::json!({"highlightStable":true,"width":f32::from(selected.width)}));
 cx.new(|_|Probe)
 }).unwrap();cx.quit();});}
