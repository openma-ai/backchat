use gpui::*;
use serde_json::{Value,json};
struct Probe;
impl Render for Probe { fn render(&mut self,_:&mut Window,_:&mut Context<Self>)->impl IntoElement {div()} }
fn starts(lines:&[WrappedLine])->Vec<usize>{let mut out=vec![];let mut offset=0;for line in lines{out.push(offset);for b in &line.wrap_boundaries{out.push(offset+line.runs()[b.run_ix].glyphs[b.glyph_ix].index)}offset+=line.text.len()+1;}out}
fn main(){Application::new().run(|cx|{
 cx.open_window(WindowOptions::default(),|w,cx|{
 let rows:Vec<Value>=serde_json::from_str(include_str!("../../../fixtures/pre-wrap.json")).unwrap();let mut failures=0;
 for(i,row)in rows.iter().enumerate(){let text=row["text"].as_str().unwrap();let width=px(row["width"].as_f64().unwrap()as f32);let mut style=TextStyle::default();style.font_family="Menlo".into();style.font_weight=FontWeight::NORMAL;let runs=[style.to_run(text.len())];
 let default=w.text_system().shape_text(text.to_owned().into(),px(11.),&runs,Some(width),None).unwrap();
 let word=w.text_system().shape_text_with_wrap_policy(text.to_owned().into(),px(11.),&runs,Some(width),None,false).unwrap();
 let default_again=w.text_system().shape_text(text.to_owned().into(),px(11.),&runs,Some(width),None).unwrap();assert_eq!(starts(&default),starts(&default_again),"cache policy isolation");
 if i==15 {let line=w.text_system().shape_line(text.to_owned().into(),px(11.),&runs,None);println!("{}",json!({"nativeGlyphs":text.char_indices().map(|(i,ch)|json!({"byte":i,"ch":ch.to_string(),"x":f32::from(line.x_for_index(i))})).collect::<Vec<_>>(),"width":f32::from(line.width)}));}
 let got=starts(&word);let height=word.iter().map(|l|f32::from(l.size(px(24.)).height)).sum::<f32>();let ok=json!(got)==row["starts"]&&(height as f64-row["height"].as_f64().unwrap()).abs()<0.01;if !ok{failures+=1}println!("{}",json!({"case":i,"ok":ok,"text":text,"width":row["width"],"expected":row["starts"],"actual":got,"height":height,"expectedHeight":row["height"]}));
 }
 let ascii:Vec<Value>=serde_json::from_str(include_str!("../../../fixtures/pre-wrap-ascii.json")).unwrap();let mut ascii_failures=0;
 for row in &ascii {let text=row[0].as_str().unwrap();let mut style=TextStyle::default();style.font_family="Menlo".into();style.font_weight=FontWeight::NORMAL;let lines=w.text_system().shape_text_with_wrap_policy(text.to_owned().into(),px(11.),&[style.to_run(text.len())],Some(px(1.)),None,false).unwrap();let got=starts(&lines).len()>1;if got!=row[1].as_bool().unwrap(){ascii_failures+=1;println!("{}",json!({"ascii":text,"expected":row[1],"actual":got}));}}
 println!("{}",json!({"asciiCases":ascii.len(),"failures":ascii_failures}));assert_eq!(ascii_failures,0);
 println!("{}",json!({"cases":rows.len(),"failures":failures}));assert_eq!(failures,0);cx.new(|_|Probe)
 }).unwrap();cx.quit();});}
