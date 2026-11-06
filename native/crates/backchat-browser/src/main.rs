//! Chromium browser process. GPUI owns all chrome; only webpage pixels cross this pipe.
//! This independent event loop avoids replacing GPUI's native NSApplication delegate.
use cef::{rc::Rc, *};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    io::{BufRead, Write},
    path::PathBuf,
    rc::Rc as Shared,
    sync::mpsc,
    time::Duration,
};
mod downloads;
#[cfg(target_os = "macos")]
mod mac;
fn emit(v: Value) {
    let out = std::io::stdout();
    let mut out = out.lock();
    let _ = serde_json::to_writer(&mut out, &v);
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}
struct State {
    unresponsive: Cell<bool>,
    devtools: Cell<bool>,
    dialog: RefCell<Option<JsdialogCallback>>,
    downloads: downloads::SharedDownloads,
    id: String,
    path: PathBuf,
    width: Cell<i32>,
    height: Cell<i32>,
    sequence: Cell<u64>,
}
wrap_render_handler! {
 struct Renderer{state:Shared<State>}
 impl RenderHandler{
  fn on_ime_composition_range_changed(&self,_browser:Option<&mut Browser>,_range:Option<&Range>,bounds:Option<&[Rect]>){emit(json!({"event":"imeBounds","tab":self.state.id,"bounds":bounds.unwrap_or(&[]).iter().map(|r|json!({"x":r.x,"y":r.y,"width":r.width,"height":r.height})).collect::<Vec<_>>()}));}
  fn view_rect(&self,_browser:Option<&mut Browser>,rect:Option<&mut Rect>){if let Some(r)=rect{r.width=self.state.width.get();r.height=self.state.height.get();}}
  fn on_paint(&self,_browser:Option<&mut Browser>,kind:PaintElementType,_dirty:Option<&[Rect]>,buffer:*const u8,width:i32,height:i32){
   if kind!=PaintElementType::VIEW||buffer.is_null()||width<=0||height<=0||width>16384||height>16384{return}
   let bytes=unsafe{std::slice::from_raw_parts(buffer,width as usize*height as usize*4)};
   let seq=self.state.sequence.get()+1;self.state.sequence.set(seq);
   let staging=self.state.path.with_extension("next");
   let result=(||->std::io::Result<()>{let mut file=std::fs::File::create(&staging)?;file.write_all(&width.to_le_bytes())?;file.write_all(&height.to_le_bytes())?;file.write_all(&seq.to_le_bytes())?;file.write_all(bytes)?;std::fs::rename(&staging,&self.state.path)})();
   if let Err(e)=result{emit(json!({"event":"error","tab":self.state.id,"message":e.to_string()}))}else{emit(json!({"event":"paint","tab":self.state.id,"sequence":seq,"width":width,"height":height}))}
  }
 }
}
wrap_display_handler! {
 struct Display{state:Shared<State>}
 impl DisplayHandler{
  fn on_address_change(&self,_browser:Option<&mut Browser>,frame:Option<&mut Frame>,url:Option<&CefString>){if frame.is_some_and(|f|f.is_main()==1){emit(json!({"event":"url","tab":self.state.id,"url":url.map(ToString::to_string)}));}}
  fn on_console_message(&self,_browser:Option<&mut Browser>,level:LogSeverity,message:Option<&CefString>,source:Option<&CefString>,_line:i32)->i32{let level=if level==LogSeverity::ERROR{"error"}else if level==LogSeverity::WARNING{"warn"}else if level==LogSeverity::INFO{"info"}else if level==LogSeverity::VERBOSE{"debug"}else{"log"};emit(json!({"event":"console","tab":self.state.id,"entry":{"level":level,"message":message.map(ToString::to_string).unwrap_or_default(),"timestamp":chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis,true),"url":source.map(ToString::to_string).unwrap_or_default()}}));1}
  fn on_title_change(&self,_browser:Option<&mut Browser>,title:Option<&CefString>){emit(json!({"event":"title","tab":self.state.id,"title":title.map(ToString::to_string)}));}
 }
}
wrap_load_handler! {
 struct Loading{state:Shared<State>}
 impl LoadHandler{
  fn on_loading_state_change(&self,_browser:Option<&mut Browser>,loading:i32,back:i32,forward:i32){emit(json!({"event":"loading","tab":self.state.id,"loading":loading!=0,"canBack":back!=0,"canForward":forward!=0}));}
  fn on_load_error(&self,_browser:Option<&mut Browser>,frame:Option<&mut Frame>,code:Errorcode,text:Option<&CefString>,url:Option<&CefString>){if code!=Errorcode::ABORTED&&frame.is_some_and(|f|f.is_main()==1){emit(json!({"event":"loadError","tab":self.state.id,"code":format!("{code:?}"),"message":text.map(ToString::to_string),"url":url.map(ToString::to_string)}));}}
 }
}
wrap_dev_tools_message_observer! {
 struct Devtools{state:Shared<State>}
 impl DevToolsMessageObserver{
  fn on_dev_tools_message(&self,_browser:Option<&mut Browser>,message:Option<&[u8]>)->i32{if let Some(value)=message.and_then(|v|serde_json::from_slice::<Value>(v).ok()){emit(json!({"event":"cdp","tab":self.state.id,"message":value}));}1}
 }
}
wrap_life_span_handler! {
 struct Lifetime{state:Shared<State>}
 impl LifeSpanHandler{
  fn on_before_popup(&self,_browser:Option<&mut Browser>,_frame:Option<&mut Frame>,_popup_id:i32,_url:Option<&CefString>,_name:Option<&CefString>,_disposition:WindowOpenDisposition,_gesture:i32,_features:Option<&PopupFeatures>,_info:Option<&mut WindowInfo>,_client:Option<&mut Option<Client>>,_settings:Option<&mut BrowserSettings>,_extra:Option<&mut Option<DictionaryValue>>,_no_access:Option<&mut i32>)->i32{1}
  fn on_before_close(&self,_browser:Option<&mut Browser>){emit(json!({"event":"closed","tab":self.state.id}));}
 }
}
wrap_jsdialog_handler! {
 struct Dialogs{state:Shared<State>}
 impl JsdialogHandler{
  fn on_jsdialog(&self,_browser:Option<&mut Browser>,_origin:Option<&CefString>,kind:JsdialogType,message:Option<&CefString>,default:Option<&CefString>,callback:Option<&mut JsdialogCallback>,_suppress:Option<&mut i32>)->i32{*self.state.dialog.borrow_mut()=callback.map(|c|c.clone());let kind=if kind==JsdialogType::PROMPT{"prompt"}else if kind==JsdialogType::CONFIRM{"confirm"}else{"alert"};let mut dialog=json!({"type":kind,"message":message.map(ToString::to_string).unwrap_or_default()});if kind=="prompt"{dialog["defaultValue"]=json!(default.map(ToString::to_string).unwrap_or_default());}emit(json!({"event":"dialog","tab":self.state.id,"dialog":dialog}));1}
  fn on_before_unload_dialog(&self,_browser:Option<&mut Browser>,message:Option<&CefString>,_reload:i32,callback:Option<&mut JsdialogCallback>)->i32{*self.state.dialog.borrow_mut()=callback.map(|c|c.clone());emit(json!({"event":"dialog","tab":self.state.id,"dialog":{"type":"beforeunload","message":message.map(ToString::to_string).unwrap_or_default()}}));1}
  fn on_reset_dialog_state(&self,_browser:Option<&mut Browser>){self.state.dialog.borrow_mut().take();emit(json!({"event":"dialogClosed","tab":self.state.id}));}
 }
}
// CEF 148 RequestHandler callbacks execute on the browser UI thread.
// Waiting retains the original non-destructive unresponsive behavior.
wrap_request_handler! {
 struct ProcessEvents{state:Shared<State>}
 impl RequestHandler{
  fn on_render_process_terminated(&self,_browser:Option<&mut Browser>,status:TerminationStatus,error_code:i32,_error_string:Option<&CefString>){
   let reason=if status==TerminationStatus::PROCESS_WAS_KILLED{"killed"}else if status==TerminationStatus::PROCESS_CRASHED{"crashed"}else if status==TerminationStatus::PROCESS_OOM{"oom"}else if status==TerminationStatus::LAUNCH_FAILED{"launch-failed"}else if status==TerminationStatus::INTEGRITY_FAILURE{"integrity-failure"}else{"abnormal-exit"};
   self.state.unresponsive.set(false);
   emit(json!({"event":"rendererCrash","tab":self.state.id,"report":{"source":"render-process-gone","message":format!("Renderer process exited ({reason})"),"reason":reason,"exitCode":error_code}}));
  }
  fn on_render_process_unresponsive(&self,_browser:Option<&mut Browser>,callback:Option<&mut UnresponsiveProcessCallback>)->i32{
   if !self.state.unresponsive.replace(true){emit(json!({"event":"rendererUnresponsive","tab":self.state.id,"report":{"source":"unresponsive","message":"Renderer became unresponsive"}}));}
   if let Some(callback)=callback{callback.wait();1}else{0}
  }
  fn on_render_process_responsive(&self,_browser:Option<&mut Browser>){self.state.unresponsive.set(false);emit(json!({"event":"rendererResponsive","tab":self.state.id}));}
 }
}
wrap_client! {
 struct PageClient{state:Shared<State>}
 impl Client{
  fn request_handler(&self)->Option<RequestHandler>{Some(ProcessEvents::new(self.state.clone()))}
  fn render_handler(&self)->Option<RenderHandler>{Some(Renderer::new(self.state.clone()))}
  fn display_handler(&self)->Option<DisplayHandler>{Some(Display::new(self.state.clone()))}
  fn load_handler(&self)->Option<LoadHandler>{Some(Loading::new(self.state.clone()))}
  fn life_span_handler(&self)->Option<LifeSpanHandler>{Some(Lifetime::new(self.state.clone()))}
  fn jsdialog_handler(&self)->Option<JsdialogHandler>{Some(Dialogs::new(self.state.clone()))}
  fn download_handler(&self)->Option<DownloadHandler>{Some(downloads::DownloadEvents::new(self.state.clone()))}
 }
}
thread_local! {static DEVICE_KEYS:RefCell<Vec<(std::time::Instant,BrowserHost)>>=RefCell::new(vec![]);}
fn dispatch_device_keys() {
    DEVICE_KEYS.with(|pending| {
        let mut pending = pending.borrow_mut();
        let now = std::time::Instant::now();
        let mut i = 0;
        while i < pending.len() {
            if pending[i].0 <= now {
                let (_, host) = pending.remove(i);
                host.set_focus(1);
                for kind in [KeyEventType::RAWKEYDOWN, KeyEventType::KEYUP] {
                    host.send_key_event(Some(&KeyEvent {
                        type_: kind,
                        windows_key_code: 77,
                        native_key_code: 46,
                        modifiers: 128 | 2,
                        ..Default::default()
                    }));
                }
            } else {
                i += 1
            }
        }
    });
}
wrap_load_handler! {
 struct DeviceToolsLoading{}
 impl LoadHandler{
  fn on_load_end(&self,browser:Option<&mut Browser>,frame:Option<&mut Frame>,_status:i32){
   if !frame.is_some_and(|f|f.is_main()==1){return}
   if let Some(host)=browser.and_then(|b|b.host()){
    DEVICE_KEYS.with(|pending|pending.borrow_mut().push((std::time::Instant::now()+Duration::from_millis(160),host)));
   }
  }
 }
}
wrap_client! {struct DeviceToolsClient{} impl Client{fn load_handler(&self)->Option<LoadHandler>{Some(DeviceToolsLoading::new())}}}
struct Tab {
    browser: Browser,
    state: Shared<State>,
    _observer: Registration,
}
fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().into()
}
fn main() -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let args = args::Args::new();
    let child_process = std::env::args().any(|a| a.starts_with("--type="));
    #[cfg(target_os = "macos")]
    let _sandbox = if child_process {
        let mut s = cef::sandbox::Sandbox::new();
        s.initialize(args.as_main_args());
        Some(s)
    } else {
        None
    };
    #[cfg(target_os = "macos")]
    let _loader = {
        let helper = child_process;
        let loader = library_loader::LibraryLoader::new(&exe, helper);
        anyhow::ensure!(loader.load(), "Chromium framework did not load");
        loader
    };
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    #[cfg(target_os = "macos")]
    if !child_process {
        mac::setup();
    }
    let result = execute_process(Some(args.as_main_args()), None, std::ptr::null_mut());
    if result >= 0 {
        std::process::exit(result)
    }
    let root = PathBuf::from(
        std::env::var_os("BACKCHAT_BROWSER_ROOT")
            .ok_or_else(|| anyhow::anyhow!("BACKCHAT_BROWSER_ROOT is required"))?,
    );
    std::fs::create_dir_all(&root)?;
    let child = exe
        .parent()
        .unwrap()
        .join("../Frameworks/BackchatBrowser Helper.app/Contents/MacOS/BackchatBrowser Helper")
        .canonicalize()?;
    // This helper is nested inside the desktop .app. CEF's default paths
    // resolve against the top-level bundle, which does not own our framework.
    // Explicit canonical paths also work when this helper is packaged alone.
    let browser_bundle = exe.parent().unwrap().join("../..").canonicalize()?;
    let framework = browser_bundle
        .join("Contents/Frameworks/Chromium Embedded Framework.framework")
        .canonicalize()?;
    let settings = Settings {
        framework_dir_path: framework.to_string_lossy().as_ref().into(),
        main_bundle_path: browser_bundle.to_string_lossy().as_ref().into(),
        browser_subprocess_path: child.to_string_lossy().as_ref().into(),
        windowless_rendering_enabled: 1,
        external_message_pump: 1,
        no_sandbox: 0,
        root_cache_path: root.join("chromium").to_string_lossy().as_ref().into(),
        log_file: root.join("chromium.log").to_string_lossy().as_ref().into(),
        ..Default::default()
    };
    anyhow::ensure!(
        initialize(
            Some(args.as_main_args()),
            Some(&settings),
            None,
            std::ptr::null_mut()
        ) == 1,
        "Chromium initialization failed"
    );
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if tx.send(v).is_err() {
                    break;
                }
            }
        }
        let _ = tx.send(json!({"op":"quit"}));
    });
    let downloads: downloads::SharedDownloads = Default::default();
    let mut tabs: HashMap<String, Tab> = HashMap::new();
    let mut quit = false;
    emit(json!({"event":"ready","engine":"Chromium","version":"148.0.7778.218"}));
    while !quit {
        do_message_loop_work();
        dispatch_device_keys();
        for tab in tabs.values() {
            if let Some(host) = tab.browser.host() {
                let open = host.has_dev_tools() != 0;
                if tab.state.devtools.replace(open) != open {
                    emit(json!({"event":"devtools","tab":tab.state.id,"devToolsOpen":open}));
                }
            }
        }
        while let Ok(v) = rx.try_recv() {
            let op = text(&v, "op");
            let id = text(&v, "tab");
            if op == "quit" {
                quit = true;
                break;
            }
            if op == "settings" {
                downloads.borrow_mut().settings = v["browser"].clone();
                continue;
            }
            if op == "downloads" {
                downloads.borrow().emit();
                continue;
            }
            if op == "downloadCancel" {
                downloads.borrow().cancel(&text(&v, "id"));
                continue;
            }
            if op == "create" {
                if tabs.contains_key(&id)
                    || id.is_empty()
                    || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    emit(
                        json!({"event":"error","tab":id,"message":"invalid or duplicate browser tab id"}),
                    );
                    continue;
                }
                let state = Shared::new(State {
                    unresponsive: Cell::new(false),
                    devtools: Cell::new(false),
                    dialog: RefCell::new(None),
                    downloads: downloads.clone(),
                    id: id.clone(),
                    path: root.join(format!("{id}.bgra")),
                    width: Cell::new(v["width"].as_i64().unwrap_or(800).clamp(1, 16384) as i32),
                    height: Cell::new(v["height"].as_i64().unwrap_or(600).clamp(1, 16384) as i32),
                    sequence: Cell::new(0),
                });
                let info = WindowInfo {
                    windowless_rendering_enabled: 1,
                    ..Default::default()
                };
                let config = BrowserSettings {
                    windowless_frame_rate: 30,
                    background_color: 0xffffffff,
                    ..Default::default()
                };
                if let Some(browser) = browser_host_create_browser_sync(
                    Some(&info),
                    Some(&mut PageClient::new(state.clone())),
                    Some(&text(&v, "url").as_str().into()),
                    Some(&config),
                    None,
                    None,
                ) {
                    let observer = browser.host().and_then(|h| {
                        h.add_dev_tools_message_observer(Some(&mut Devtools::new(state.clone())))
                    });
                    if let Some(observer) = observer {
                        tabs.insert(
                            id.clone(),
                            Tab {
                                browser,
                                state,
                                _observer: observer,
                            },
                        );
                        emit(json!({"event":"created","tab":id}));
                    }
                } else {
                    emit(
                        json!({"event":"error","tab":id,"message":"Chromium could not create this tab"}),
                    );
                }
                continue;
            }
            let Some(tab) = tabs.get_mut(&id) else {
                continue;
            };
            let Some(host) = tab.browser.host() else {
                continue;
            };
            match op.as_str() {
                "dialogResponse" => {
                    let callback = { tab.state.dialog.borrow_mut().take() };
                    if let Some(callback) = callback {
                        let text = text(&v, "text");
                        callback.cont(
                            v["accept"].as_bool().unwrap_or(false) as i32,
                            Some(&text.as_str().into()),
                        );
                        emit(json!({"event":"dialogClosed","tab":id}));
                    }
                }
                "navigate" => {
                    if let Some(frame) = tab.browser.main_frame() {
                        frame.load_url(Some(&text(&v, "url").as_str().into()));
                    }
                }
                "back" => tab.browser.go_back(),
                "forward" => tab.browser.go_forward(),
                "reload" => tab.browser.reload(),
                "stop" => tab.browser.stop_load(),
                "resize" => {
                    tab.state
                        .width
                        .set(v["width"].as_i64().unwrap_or(800).clamp(1, 16384) as i32);
                    tab.state
                        .height
                        .set(v["height"].as_i64().unwrap_or(600).clamp(1, 16384) as i32);
                    host.was_resized();
                }
                "print" => host.print(),
                "deviceToolbar" => host.show_dev_tools(
                    Some(&WindowInfo {
                        window_name: "Backchat Developer Tools".into(),
                        bounds: Rect {
                            x: 100,
                            y: 100,
                            width: 1100,
                            height: 760,
                        },
                        ..Default::default()
                    }),
                    Some(&mut DeviceToolsClient::new()),
                    Some(&BrowserSettings::default()),
                    None,
                ),
                "find" => host.find(
                    Some(&text(&v, "text").as_str().into()),
                    v["forward"].as_bool().unwrap_or(true) as i32,
                    0,
                    v["next"].as_bool().unwrap_or(false) as i32,
                ),
                "stopFind" => host.stop_finding(0),
                "edit" => {
                    if let Some(f) = tab.browser.main_frame() {
                        match text(&v, "action").as_str() {
                            "copy" => f.copy(),
                            "paste" => f.paste(),
                            "cut" => f.cut(),
                            "selectAll" => f.select_all(),
                            "undo" => f.undo(),
                            "redo" => f.redo(),
                            _ => {}
                        }
                    }
                }
                "focus" => host.set_focus(v["focused"].as_bool().unwrap_or(true) as i32),
                "zoom" => host.set_zoom_level(v["level"].as_f64().unwrap_or(0.)),
                "hidden" => host.was_hidden(v["hidden"].as_bool().unwrap_or(false) as i32),
                "cdp" => {
                    let bytes = serde_json::to_vec(&v["message"])?;
                    host.send_dev_tools_message(Some(&bytes));
                }
                "mouse" => {
                    let e = MouseEvent {
                        x: v["x"].as_i64().unwrap_or(0) as i32,
                        y: v["y"].as_i64().unwrap_or(0) as i32,
                        modifiers: v["modifiers"].as_u64().unwrap_or(0) as u32,
                    };
                    let kind = text(&v, "kind");
                    if kind == "move" {
                        host.send_mouse_move_event(Some(&e), 0)
                    } else if kind == "wheel" {
                        host.send_mouse_wheel_event(
                            Some(&e),
                            v["dx"].as_i64().unwrap_or(0) as i32,
                            v["dy"].as_i64().unwrap_or(0) as i32,
                        )
                    } else {
                        let button = match text(&v, "button").as_str() {
                            "right" => MouseButtonType::RIGHT,
                            "middle" => MouseButtonType::MIDDLE,
                            _ => MouseButtonType::LEFT,
                        };
                        host.send_mouse_click_event(
                            Some(&e),
                            button,
                            (kind == "up") as i32,
                            v["count"].as_i64().unwrap_or(1) as i32,
                        )
                    }
                }
                "key" => {
                    let event = KeyEvent {
                        type_: match text(&v, "kind").as_str() {
                            "up" => KeyEventType::KEYUP,
                            "char" => KeyEventType::CHAR,
                            _ => KeyEventType::RAWKEYDOWN,
                        },
                        modifiers: v["modifiers"].as_u64().unwrap_or(0) as u32,
                        windows_key_code: v["code"].as_i64().unwrap_or(0) as i32,
                        native_key_code: v["native"].as_i64().unwrap_or(0) as i32,
                        character: v["character"].as_u64().unwrap_or(0) as u16,
                        unmodified_character: v["character"].as_u64().unwrap_or(0) as u16,
                        ..Default::default()
                    };
                    host.send_key_event(Some(&event));
                }
                "close" => {
                    host.close_browser(1);
                    tabs.remove(&id);
                }
                _ => emit(
                    json!({"event":"error","tab":id,"message":format!("unknown browser command {op}")}),
                ),
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    for tab in tabs.values() {
        if let Some(h) = tab.browser.host() {
            h.close_browser(1)
        }
    }
    tabs.clear();
    for _ in 0..20 {
        do_message_loop_work();
        std::thread::sleep(Duration::from_millis(10));
    }
    shutdown();
    Ok(())
}
