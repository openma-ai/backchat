mod input;
mod theme;
mod layout;
mod app;
mod markdown;
mod composer_logic;
mod assets;
mod http;
mod terminal;
mod browser;
mod testing;
mod native_chrome;
use gpui::*;
use gpui::prelude::*;
use std::path::PathBuf;

#[derive(Clone,PartialEq,serde::Deserialize,schemars::JsonSchema,Action)]
pub struct OpenLink{pub url:String}

actions!(backchat,[Quit,NewChat,NewWindow,Settings,Search,ZoomIn,ZoomOut,ActualSize]);
fn open_window(cx:&mut App,root:PathBuf){
 let bounds=Bounds::centered(None,size(px(1280.),px(820.)),cx);
 let result=cx.open_window(WindowOptions{window_bounds:Some(WindowBounds::Windowed(bounds)),titlebar:Some(TitlebarOptions{title:Some("Backchat".into()),appears_transparent:true,traffic_light_position:Some(point(px(23.),px(19.)))}),window_min_size:Some(size(px(720.),px(480.))),..Default::default()},move |w,cx|cx.new(|cx|app::Backchat::new(root,w,cx)));
 match result{Ok(window)=>testing::install(window.into(),cx),Err(e)=>eprintln!("Could not open Backchat window: {e:#}")}cx.activate(true);
}
fn main(){
 let root=backchat_core::settings::storage_root();
 Application::new().with_assets(assets::Assets).with_http_client(std::sync::Arc::new(http::MediaHttpClient)).run(move |cx|{
  input::bind_keys(cx);terminal::bind_keys(cx);
  cx.bind_keys([KeyBinding::new("cmd-q",Quit,None),KeyBinding::new("cmd-n",NewChat,None),KeyBinding::new("cmd-shift-n",NewWindow,None),KeyBinding::new("cmd-,",Settings,None),KeyBinding::new("cmd-k",Search,None),KeyBinding::new("ctrl-k",Search,None),KeyBinding::new("cmd-+",ZoomIn,None),KeyBinding::new("cmd--",ZoomOut,None),KeyBinding::new("cmd-0",ActualSize,None)]);
  cx.on_action(|_:&Quit,cx|cx.quit());let r=root.clone();cx.on_action(move |_:&NewWindow,cx|open_window(cx,r.clone()));
  cx.set_menus(vec![Menu{name:"Backchat".into(),items:vec![MenuItem::action("Settings…",Settings),MenuItem::separator(),MenuItem::action("Quit Backchat",Quit)]},Menu{name:"File".into(),items:vec![MenuItem::action("New Chat",NewChat),MenuItem::action("New Window",NewWindow),MenuItem::separator(),MenuItem::action("Search…",Search)]},Menu{name:"Edit".into(),items:vec![MenuItem::action("Undo",input::Undo),MenuItem::action("Redo",input::Redo),MenuItem::separator(),MenuItem::action("Cut",input::Cut),MenuItem::action("Copy",input::Copy),MenuItem::action("Paste",input::Paste),MenuItem::action("Select All",input::SelectAll)]},Menu{name:"View".into(),items:vec![MenuItem::action("Actual Size",ActualSize),MenuItem::action("Zoom In",ZoomIn),MenuItem::action("Zoom Out",ZoomOut)]}]);
  open_window(cx,root.clone());
 });
}
