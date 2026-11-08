mod frame_observation;
mod app;
mod assets;
mod browser;
mod composer_logic;
mod http;
mod input;
mod layout;
mod markdown;
mod native_chrome;
mod native_testing;
mod quit_coordinator;
mod accessibility;
mod disclosure;
mod chat_animation;
mod i18n;
mod startup_loader;
mod openma_services;
mod selection;
mod syntax;
mod terminal;
mod testing;
mod theme;
mod tool_presentation;
mod title_text;
mod backdrop;
use gpui::prelude::*;
use gpui::*;
use std::path::PathBuf;

#[derive(Clone, PartialEq, serde::Deserialize, schemars::JsonSchema, Action)]
pub struct OpenLink {
    pub url: String,
}

actions!(
    backchat,
    [
        Quit, NewChat, NewWindow, Settings, Search, ZoomIn, ZoomOut, ActualSize, ClosePopup
    ]
);
fn open_window(cx: &mut App, root: PathBuf) {
    let startup =
        backchat_core::telemetry::Telemetry::shared(&root, env!("CARGO_PKG_VERSION")).startup();
    let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
    let result = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Backchat".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(23.), px(19.))),
            }),
            window_min_size: Some(size(px(720.), px(480.))),
            ..Default::default()
        },
        move |w, cx| cx.new(|cx| app::Backchat::new(root, w, cx)),
    );
    match result {
        Ok(window) => {
            let _ = window.update(cx, |_, w, _| w.on_next_frame(move |_, _| drop(startup)));
            testing::install(window.into(), cx)
        }
        Err(e) => eprintln!("Could not open Backchat window: {e:#}"),
    }
    cx.activate(true);
}
fn request_application_quit(root: &std::path::Path, cx: &mut App) {
    let mut windows = cx.windows();
    if let Some(active) = cx.active_window() {
        windows.retain(|handle| *handle != active);
        windows.insert(0, active);
    }
    for handle in windows {
        if handle.update(cx, |_, window, cx| {
            if let Some(view) = window.root::<app::Backchat>().flatten() {
                view.update(cx, |s, cx| s.request_quit(window, cx));
                true
            } else { false }
        }).unwrap_or(false) { return; }
    }
    let needs_confirmation = backchat_core::runtime::Runtime::shared(root)
        .is_ok_and(|runtime| runtime.sender().has_local_processes())
        || openma_services::hosted_runner_active(root);
    let language = backchat_core::settings::SettingsStore::open(root).ok()
        .map(|settings| settings.current()["appearance"]["language"].as_str().unwrap_or("system").to_owned())
        .unwrap_or_else(|| "system".into());
    let zh = i18n::is_chinese(&language);
    quit_coordinator::request(needs_confirmation, zh, None, cx);
}

fn main() {
    let root = backchat_core::settings::storage_root();
    let diagnostics = backchat_core::diagnostics::install(&root);
    diagnostics.record(
        "app.start",
        serde_json::json!({"version":env!("CARGO_PKG_VERSION")}),
        "info",
        "main",
    );
    Application::new()
        .with_assets(assets::Assets)
        .with_http_client(std::sync::Arc::new(http::MediaHttpClient))
        .run(move |cx| {
            let request_root = root.clone();
            cx.on_quit_requested(move |cx| request_application_quit(&request_root, cx));
            let quit_root = root.clone();
            cx.on_app_quit(move |cx| {
                for handle in cx.windows() {
                    let _ = handle.update(cx, |_, window, cx| {
                        if let Some(view) = window.root::<app::Backchat>().flatten() {
                            view.update(cx, |s, cx| s.dispose_window_work(cx));
                        }
                    });
                }
                let root = quit_root.clone();
                cx.background_executor().spawn(async move {
                    backchat_core::control_server::ControlServer::close_root(&root);
                    openma_services::stop_process_services(&root);
                    if let Ok(runtime) = backchat_core::runtime::Runtime::shared(&root) {
                        if let Err(error) =
                            runtime.sender().shutdown(std::time::Duration::from_secs(7))
                        {
                            backchat_core::diagnostics::event(
                                "app.shutdown",
                                serde_json::json!({"error":error.to_string()}),
                                "error",
                                "main",
                            );
                        }
                    }
                    backchat_core::telemetry::flush_all();
                    backchat_core::diagnostics::flush();
                })
            })
            .detach();
            input::bind_keys(cx);
            terminal::bind_keys(cx);
            cx.bind_keys([
                KeyBinding::new("escape", ClosePopup, Some("Backchat")),
                KeyBinding::new("cmd-q", Quit, None),
                KeyBinding::new("cmd-n", NewChat, None),
                KeyBinding::new("cmd-shift-n", NewWindow, None),
                KeyBinding::new("cmd-,", Settings, None),
                KeyBinding::new("cmd-k", Search, None),
                KeyBinding::new("ctrl-k", Search, None),
                KeyBinding::new("cmd-+", ZoomIn, None),
                KeyBinding::new("cmd--", ZoomOut, None),
                KeyBinding::new("cmd-0", ActualSize, None),
            ]);
            let action_root = root.clone();
            cx.on_action(move |_: &Quit, cx| request_application_quit(&action_root, cx));
            let r = root.clone();
            cx.on_action(move |_: &NewWindow, cx| open_window(cx, r.clone()));
            cx.set_menus(vec![
                Menu {
                    name: "Backchat".into(),
                    items: vec![
                        MenuItem::action("Settings…", Settings),
                        MenuItem::separator(),
                        MenuItem::action("Quit Backchat", Quit),
                    ],
                },
                Menu {
                    name: "File".into(),
                    items: vec![
                        MenuItem::action("New Chat", NewChat),
                        MenuItem::action("New Window", NewWindow),
                        MenuItem::separator(),
                        MenuItem::action("Search…", Search),
                    ],
                },
                Menu {
                    name: "Edit".into(),
                    items: vec![
                        MenuItem::action("Undo", input::Undo),
                        MenuItem::action("Redo", input::Redo),
                        MenuItem::separator(),
                        MenuItem::action("Cut", input::Cut),
                        MenuItem::action("Copy", input::Copy),
                        MenuItem::action("Paste", input::Paste),
                        MenuItem::action("Select All", input::SelectAll),
                    ],
                },
                Menu {
                    name: "View".into(),
                    items: vec![
                        MenuItem::action("Actual Size", ActualSize),
                        MenuItem::action("Zoom In", ZoomIn),
                        MenuItem::action("Zoom Out", ZoomOut),
                    ],
                },
            ]);
            open_window(cx, root.clone());
        });
    diagnostics.record("app.quit", serde_json::json!({}), "info", "main");
    diagnostics.flush();
}
