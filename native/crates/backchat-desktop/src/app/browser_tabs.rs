//! Browser tabs retain original per-task lifetime and shared in-memory Chromium profile.
use super::*;
mod annotations;
mod chrome;
mod metadata;

use crate::browser::{BrowserEvent, BrowserView};
use backchat_core::browser::{BrowserService, normalize_url};
struct Tab {
    id: String,
    view: Entity<BrowserView>,
    address: Entity<TextInput>,
    find: Entity<TextInput>,
    find_open: bool,
    dialog_input: Entity<TextInput>,
    zoom: f64,
}
#[derive(Default)]
struct Bucket {
    tabs: Vec<Tab>,
    active: usize,
}
pub(super) struct BrowserPanel {
    page_focus_pending: Option<String>,
    dialog_focus_pending: Option<String>,
    restoring_side: Option<String>,
    annotation: annotations::AnnotationState,
    plugin_windows: HashMap<String, WindowHandle<BrowserView>>,
    plugin_logs: HashMap<String, Vec<Value>>,
    plugin_dialogs: HashMap<String, Value>,
    pub(super) service: Option<BrowserService>,
    pub(super) bridge: Option<backchat_core::browser_extension::ExtensionBridge>,
    pub(super) bridge_error: Option<String>,
    pub(super) settings_choice: Option<String>,
    pub(super) clearing: bool,
    harness: Option<backchat_core::browser_harness::BrowserHarness>,
    subscription: Option<backchat_core::browser_harness::BrowserSubscription>,
    buckets: HashMap<String, Bucket>,
    pub visible: bool,
    pub width: f32,
    pub drag: Option<(f32, f32)>,
    menu: bool,
    downloads: Vec<Value>,
    data_panel: Option<String>,
    clear_kinds: HashSet<String>,
    history: Vec<Value>,
    pending: HashMap<(String, u64), String>,
    favicon_images: std::cell::RefCell<HashMap<String, Option<ImageSource>>>,
}
impl BrowserPanel {
    pub fn new(root: &std::path::Path) -> Self {
        let history = std::fs::read(root.join("browser-recent-visits.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let (bridge, bridge_error) =
            match backchat_core::browser_extension::ExtensionBridge::shared() {
                Ok(b) => (Some(b), None),
                Err(e) => (None, Some(e.to_string())),
            };
        let harness = backchat_core::browser_harness::BrowserHarness::shared(root).ok();
        let subscription = harness.as_ref().map(|h| h.subscribe());
        Self {
            page_focus_pending: None,
            dialog_focus_pending: None,
            restoring_side: None,
            annotation: annotations::AnnotationState::default(),
            plugin_windows: HashMap::new(),
            plugin_logs: HashMap::new(),
            plugin_dialogs: HashMap::new(),
            service: None,
            bridge,
            bridge_error,
            settings_choice: None,
            clearing: false,
            harness,
            subscription,
            buckets: HashMap::new(),
            visible: false,
            width: 380.,
            drag: None,
            menu: false,
            downloads: vec![],
            data_panel: None,
            clear_kinds: ["history", "cookies", "cache"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            history,
            pending: HashMap::new(),
            favicon_images: Default::default(),
        }
    }
    pub fn apply_theme(&self, t: Theme, cx: &mut Context<Backchat>) {
        for tab in self.buckets.values().flat_map(|b| &b.tabs) {
            for input in [&tab.address, &tab.find, &tab.dialog_input] {
                input.update(cx, |i, cx| {
                    i.foreground = t.fg;
                    i.hint = t.subtle;
                    i.font_size = 12.;
                    cx.notify();
                });
            }
        }
    }
}
impl Backchat {
    fn browser_key(&self) -> String {
        if self.active.starts_with("draft") {
            String::from("home")
        } else {
            self.active.clone()
        }
    }
    fn browser_tab(&self) -> Option<&Tab> {
        self.browser_panel
            .buckets
            .get(&self.browser_key())
            .and_then(|b| b.tabs.get(b.active))
    }
    pub(super) fn open_browser_url(&mut self, url: &str, cx: &mut Context<Self>) {
        let task = self.browser_key();
        self.open_browser_url_for(&task, url, cx)
    }
    fn open_browser_url_for(&mut self, task: &str, url: &str, cx: &mut Context<Self>) {
        if self.config["browser"]["enabled"] == false {
            cx.open_url(url);
            return;
        }
        if self.browser_panel.service.is_none() {
            match BrowserService::spawn(&self.root.join("browser-native")) {
                Ok(s) => self.browser_panel.service = Some(s),
                Err(e) => {
                    self.notice = Some(format!("Could not open browser: {e:#}"));
                    cx.notify();
                    return;
                }
            }
        }
        if let Some(service) = &self.browser_panel.service {
            let _ = service.send(json!({"op":"settings","browser":self.config["browser"]}));
        }
        let url = normalize_url(url);
        let tab = match self.browser_panel.service.as_ref().unwrap().create_tab(
            &url,
            self.browser_panel.width as u32,
            600,
        ) {
            Ok(t) => t,
            Err(e) => {
                self.notice = Some(e.to_string());
                cx.notify();
                return;
            }
        };
        let id = tab.id.clone();
        let view = cx.new(|cx| BrowserView::from_tab(tab, cx));
        let zoom = self.config["browser"]["default_zoom"]
            .as_f64()
            .unwrap_or(1.);
        view.update(cx, |v, cx| {
            v.command(json!({"op":"zoom","level":zoom.ln()/1.2f64.ln()}), cx)
        });
        let address = cx.new(|cx| TextInput::new("Enter URL or search…", false, cx));
        let find = cx.new(|cx| TextInput::new("Find in page", false, cx));
        let dialog_input = cx.new(|cx| TextInput::new("", false, cx));
        address.update(cx, |i, cx| {
            i.set_text(
                if url == "about:blank" {
                    String::new()
                } else {
                    url.clone()
                },
                cx,
            )
        });
        let target = view.clone();
        let dialog_id = id.clone();
        cx.subscribe(&dialog_input, move |s, input, event, cx| {
            let accept = match event {
                InputEvent::Submit { .. } => Some(true),
                InputEvent::Escape => Some(false),
                _ => None,
            };
            if let Some(accept) = accept {
                let text = input.read(cx).text();
                target.update(cx, |v, cx| {
                    v.command(
                        json!({"op":"dialogResponse","accept":accept,"text":text}),
                        cx,
                    )
                });
                s.browser_panel.plugin_dialogs.remove(&dialog_id);
                s.browser_panel.page_focus_pending = Some(dialog_id.clone());
                cx.notify();
            }
        })
        .detach();
        let target = view.clone();
        cx.subscribe(&address, move |_, input, event, cx| {
            if let InputEvent::Submit { .. } = event {
                let value = normalize_url(&input.read(cx).text());
                target.update(cx, |v, cx| v.navigate(&value, cx));
            }
        })
        .detach();
        let target = view.clone();
        let tab_id = id.clone();
        cx.subscribe(&find, move |s, input, event, cx| {
            let query = input.read(cx).text().trim().to_owned();
            match event {
                InputEvent::Changed(_) => target.update(cx, |v, cx| {
                    v.command(
                        if query.is_empty() {
                            json!({"op":"stopFind"})
                        } else {
                            json!({"op":"find","text":query,"forward":true,"next":false})
                        },
                        cx,
                    )
                }),
                InputEvent::Submit { .. } if !query.is_empty() => target.update(cx, |v, cx| {
                    v.command(
                        json!({"op":"find","text":query,"forward":true,"next":true}),
                        cx,
                    )
                }),
                InputEvent::Escape => {
                    s.browser_panel.page_focus_pending = Some(tab_id.clone());
                    for t in s
                        .browser_panel
                        .buckets
                        .values_mut()
                        .flat_map(|b| &mut b.tabs)
                    {
                        if t.id == tab_id {
                            t.find_open = false;
                            t.find.update(cx, |i, cx| i.set_text("", cx));
                        }
                    }
                    target.update(cx, |v, cx| v.command(json!({"op":"stopFind"}), cx));
                    cx.notify();
                }
                _ => {}
            }
        })
        .detach();
        let tabid = id.clone();
        cx.subscribe(&view, move |s, _, e: &BrowserEvent, cx| {
            s.browser_event(&tabid, &e.0, cx)
        })
        .detach();
        let bucket = self
            .browser_panel
            .buckets
            .entry(task.to_owned())
            .or_default();
        bucket.tabs.push(Tab {
            id: id.clone(),
            view,
            address,
            find,
            find_open: false,
            dialog_input,
            zoom: self.config["browser"]["default_zoom"]
                .as_f64()
                .unwrap_or(1.),
        });
        bucket.active = bucket.tabs.len() - 1;
        if task == self.browser_key() {
            self.browser_panel.visible = true;
            self.right = false;
            if let Some(side) = self.browser_panel.restoring_side.clone() {
                self.patch_side_tool(&side, json!({"payload":url,"browserTabId":id}), cx);
            } else {
                self.open_side_tool(
                    "browser",
                    json!({"url":url,"browserTabId":id}),
                    "Browser",
                    cx,
                );
            }
        }
        self.browser_panel.apply_theme(self.theme, cx);
        cx.notify();
    }
    fn browser_event(&mut self, id: &str, v: &Value, cx: &mut Context<Self>) {
        if v["event"] == "url" && self.browser_panel.annotation.tab == id {
            self.cancel_browser_annotation(cx);
        }
        if v["event"] == "console" {
            self.browser_panel
                .plugin_logs
                .entry(id.to_owned())
                .or_default()
                .push(v["entry"].clone());
        }
        if v["event"] == "dialog" {
            self.browser_panel.dialog_focus_pending = Some(id.into());
            self.browser_panel
                .plugin_dialogs
                .insert(id.to_owned(), v["dialog"].clone());
            for tab in self.browser_panel.buckets.values().flat_map(|b| &b.tabs) {
                if tab.id == id {
                    tab.dialog_input.update(cx, |i, cx| {
                        i.set_text(
                            v["dialog"]["defaultValue"]
                                .as_str()
                                .unwrap_or("")
                                .to_owned(),
                            cx,
                        )
                    });
                }
            }
        }
        if v["event"] == "dialogClosed" {
            self.browser_panel.plugin_dialogs.remove(id);
            self.browser_panel.page_focus_pending = Some(id.into());
        }
        if v["event"] == "faviconCandidate" || v["event"] == "domReady" {
            self.load_browser_favicon(id, v.get("url").and_then(Value::as_str), cx);
        }
        if v["event"] == "downloads" {
            self.browser_panel.downloads = v["downloads"].as_array().cloned().unwrap_or_default();
        }
        if v["event"] == "url" {
            let url = v["url"].as_str().unwrap_or("");
            for tab in self
                .browser_panel
                .buckets
                .values_mut()
                .flat_map(|b| &mut b.tabs)
            {
                if tab.id == id {
                    tab.address.update(cx, |i, cx| {
                        i.set_text(
                            if url == "about:blank" {
                                String::new()
                            } else {
                                url.to_owned()
                            },
                            cx,
                        )
                    });
                }
            }
            if url.starts_with("https://") || url.starts_with("http://") {
                let key = visit_key(url);
                let old = self
                    .browser_panel
                    .history
                    .iter()
                    .find(|x| visit_key(x["url"].as_str().unwrap_or("")) == key)
                    .cloned()
                    .unwrap_or(json!({}));
                self.browser_panel
                    .history
                    .retain(|x| visit_key(x["url"].as_str().unwrap_or("")) != key);
                let mut row = old;
                row["url"] = json!(url);
                row["visitedAt"] = json!(chrono::Utc::now().timestamp_millis());
                self.browser_panel.history.insert(0, row);
                self.browser_panel.history.truncate(12);
                self.save_browser_history();
            }
        }
        if v["event"] == "title" {
            let url = self
                .browser_panel
                .buckets
                .values()
                .flat_map(|b| &b.tabs)
                .find(|t| t.id == id)
                .map(|t| t.view.read(cx).url().to_owned());
            if let Some(url) = url {
                if let Some(row) = self
                    .browser_panel
                    .history
                    .iter_mut()
                    .find(|x| visit_key(x["url"].as_str().unwrap_or("")) == visit_key(&url))
                {
                    row["title"] = v["title"].clone();
                    self.save_browser_history();
                }
            }
        }
        if v["event"] == "cdp" {
            if let Some(request) = v["message"]["id"].as_u64() {
                if let Some(action) = self.browser_panel.pending.remove(&(id.into(), request)) {
                    if action == "favicon" {
                        if let Some(value) = v["message"]["result"]["result"]["value"].as_str().filter(|s|backchat_core::browser_metadata::image_data_url(s)) { self.publish_browser_favicon(id,value,cx); }
                    } else if let Some(error) = v["message"].get("error") {
                        self.notice = Some(format!("Browser action failed: {error}"));
                    } else if action == "screenshot" {
                        self.save_browser_screenshot(&v["message"]["result"]);
                    }
                }
            }
        }
        if matches!(v["event"].as_str(), Some("title" | "url")) {
            let patch = if v["event"] == "title" {
                json!({"label":v["title"]})
            } else { json!({"payload":v["url"],"label":metadata::navigation_label(v["url"].as_str().unwrap_or("")),"faviconUrl":null}) };
            self.patch_browser_side_metadata(id,patch,cx);
        }
        cx.notify();
    }
    fn save_browser_history(&self) {
        let _ = std::fs::write(
            self.root.join("browser-recent-visits.json"),
            serde_json::to_vec(&self.browser_panel.history).unwrap_or_default(),
        );
    }
    fn save_browser_screenshot(&mut self, value: &Value) {
        use base64::Engine;
        let result = (|| -> anyhow::Result<PathBuf> {
            let bytes = base64::engine::general_purpose::STANDARD.decode(
                value["data"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Screenshot response has no data"))?,
            )?;
            let base=backchat_core::browser_downloads::directory(self.config["browser"]["download_path"].as_str(),&PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Downloads"));
            std::fs::create_dir_all(&base)?;
            let path=backchat_core::browser_downloads::path(&base,"page-screenshot.png",chrono::Utc::now().timestamp_millis(),&Uuid::new_v4().to_string());
            use std::io::Write;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?
                .write_all(&bytes)?;
            Ok(path)
        })();
        self.notice = Some(match result {
            Ok(p) => format!("Screenshot saved\n{}", p.display()),
            Err(e) => format!("Could not capture screenshot: {e:#}"),
        });
    }
    fn browser_action(&mut self, action: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.browser_panel.menu = false;
        let Some(tab) = self.browser_tab() else {
            return;
        };
        let view = tab.view.clone();
        let id = tab.id.clone();
        let url = view.read(cx).url().to_owned();
        let find = tab.find.clone();
        match action {
            "annotate" => self.toggle_browser_annotation(cx),
            "new" => self.open_browser_url("about:blank", cx),
            "back" | "forward" | "reload" | "print" | "deviceToolbar" => {
                view.update(cx, |v, cx| v.command(json!({"op":action}), cx))
            }
            "external" => {
                if url.to_ascii_lowercase().starts_with("http://")
                    || url.to_ascii_lowercase().starts_with("https://")
                {
                    cx.open_url(&url)
                }
            }
            "copy" => cx.write_to_clipboard(ClipboardItem::new_string(url)),
            "find" => {
                if let Some(b) = self.browser_panel.buckets.get_mut(&self.browser_key()) {
                    if let Some(t) = b.tabs.get_mut(b.active) {
                        t.find_open = true;
                    }
                }
                w.focus(&find.read(cx).focus);
            }
            "closeFind" => {
                if let Some(b) = self.browser_panel.buckets.get_mut(&self.browser_key()) {
                    if let Some(t) = b.tabs.get_mut(b.active) {
                        t.find_open = false;
                        t.find.update(cx, |i, cx| i.set_text("", cx));
                    }
                }
                w.focus(&view.read(cx).focus);
                view.update(cx, |v, cx| v.command(json!({"op":"stopFind"}), cx));
            }
            "screenshot" => match view.update(cx, |v, _| {
                v.cdp(
                    "Page.captureScreenshot",
                    json!({"format":"png","captureBeyondViewport":false}),
                )
            }) {
                Ok(request) => {
                    self.browser_panel
                        .pending
                        .insert((id, request), "screenshot".into());
                }
                Err(e) => self.notice = Some(e.to_string()),
            },
            "zoomIn" | "zoomOut" | "zoomReset" => {
                let bucket = self
                    .browser_panel
                    .buckets
                    .get_mut(&self.browser_key())
                    .unwrap();
                let tab = &mut bucket.tabs[bucket.active];
                tab.zoom = if action == "zoomReset" {
                    1.
                } else {
                    ((tab.zoom + if action == "zoomIn" { 0.1 } else { -0.1 }) * 10.)
                        .round()
                        .clamp(5., 20.)
                        / 10.
                };
                let zoom = tab.zoom;
                view.update(cx, |v, cx| {
                    v.command(json!({"op":"zoom","level":zoom.ln()/1.2f64.ln()}), cx)
                });
            }
            "downloads" | "credentials" | "clearData" | "import" => {
                self.browser_panel.data_panel = Some(action.into());
                if let Some(service) = &self.browser_panel.service {
                    let _ = service.send(json!({"op":"downloads"}));
                }
            }
            "settings" => {
                self.previous_page = self.page.clone();
                self.page = Page::Settings("browser".into());
            }
            _ => {}
        }
        cx.notify();
    }
    pub(super) fn render_browser_panel(&self, cx: &Context<Self>) -> Stateful<Div> {
        self.render_browser_panel_inner(cx, false)
    }
    fn render_browser_panel_inner(&self, cx: &Context<Self>, unified: bool) -> Stateful<Div> {
        let l = self.layout();
        let mut panel = div()
            .id("browser-panel")
            .relative()
            .w(px(self.browser_panel.width))
            .min_w(px(280.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(self.theme.bg)
            .border_l_1()
            .border_color(self.theme.border);
        let mut tabs = div().flex().items_center().h(px(40.)).px_3().gap_1();
        if let Some(bucket) = self.browser_panel.buckets.get(&self.browser_key()) {
            for (index, tab) in bucket.tabs.iter().enumerate() {
                let label = if tab.view.read(cx).title().is_empty() {
                    "Browser".into()
                } else {
                    tab.view.read(cx).title().to_owned()
                };
                let id = tab.id.clone();
                let favicon=self.side_tabs_snapshot().into_iter().find(|row|row["browserTabId"]==id).and_then(|row|row["faviconUrl"].as_str().map(str::to_owned));
                tabs = tabs.child(
                    div()
                        .flex()
                        .items_center()
                        .max_w(px(180.))
                        .rounded_md()
                        .when(bucket.active == index, |d| d.bg(self.theme.panel))
                        .child(
                            self.button(format!("browser-tab-{index}"), "")
                                .child(self.browser_favicon(favicon.as_deref(), l.px(14.),bucket.active==index))
                                .child(label)
                                .truncate()
                                .text_size(px(12.))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if let Some(b) =
                                        s.browser_panel.buckets.get_mut(&s.browser_key())
                                    {
                                        b.active = index;
                                    }
                                    cx.notify()
                                })),
                        )
                        .child(self.button(format!("browser-close-{index}"), "×").on_click(
                            cx.listener(move |s, _, _, cx| {
                                if let Some(b) = s.browser_panel.buckets.get_mut(&s.browser_key()) {
                                    b.tabs.retain(|t| t.id != id);
                                    b.active = b.active.min(b.tabs.len().saturating_sub(1));
                                    if b.tabs.is_empty() {
                                        s.browser_panel.visible = false
                                    }
                                }
                                cx.notify()
                            }),
                        )),
                );
            }
        }
        tabs = tabs
            .child(
                self.button("browser-new", "+")
                    .on_click(cx.listener(|s, _, _, cx| s.open_browser_url("about:blank", cx))),
            )
            .child(div().flex_1())
            .child(
                self.button("browser-hide", "×")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.browser_panel.visible = false;
                        cx.notify()
                    })),
            );
        if !unified {
            panel = panel.child(tabs);
        }
        let Some(tab) = self.browser_tab() else {
            return panel;
        };
        let mut toolbar = div().flex().items_center().gap_1().px_3().pt_1().pb(px(6.));
        for (action, label, enabled) in [
            ("back", "arrow-left.svg", tab.view.read(cx).can_back()),
            (
                "forward",
                "arrow-right.svg",
                tab.view.read(cx).can_forward(),
            ),
            ("reload", "refresh.svg", true),
        ] {
            toolbar = toolbar.child(
                self.button(format!("browser-{action}"), "")
                    .child(icon(label, l.px(14.)))
                    .w(px(l.px(28.)))
                    .h(px(l.px(28.)))
                    .when(!enabled, |d| d.opacity(0.35))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if enabled {
                            s.browser_action(action, w, cx)
                        }
                    })),
            );
        }
        toolbar = toolbar
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(28.))
                    .rounded_md()
                    .border_1()
                    .border_color(self.theme.border)
                    .bg(self.theme.panel)
                    .px_3()
                    .py_1()
                    .child(tab.address.clone()),
            )
            .child(
                self.button("browser-external", "")
                    .child(icon("external-link.svg", l.px(14.)))
                    .size(px(l.px(28.)))
                    .on_click(cx.listener(|s, _, w, cx| s.browser_action("external", w, cx))),
            )
            .child(
                self.button("browser-annotate", "")
                    .child(icon("message-circle-plus.svg", l.px(14.)))
                    .size(px(l.px(28.)))
                    .when(self.browser_panel.annotation.picker.is_some(), |d| {
                        d.bg(self.theme.hover)
                    })
                    .on_click(cx.listener(|s, _, w, cx| s.browser_action("annotate", w, cx))),
            )
            .child(
                self.button("browser-menu", "")
                    .child(icon("ellipsis-vertical.svg", l.px(14.)))
                    .size(px(l.px(28.)))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.browser_panel.menu = !s.browser_panel.menu;
                        cx.notify()
                    })),
            );
        panel = panel.child(toolbar);
        if tab.find_open {
            panel =
                panel.child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(36.))
                        .border_b_1()
                        .border_color(self.theme.border)
                        .px_3()
                        .child(div().flex_1().child(tab.find.clone()))
                        .child(self.button("browser-find-close", "×").on_click(
                            cx.listener(|s, _, w, cx| s.browser_action("closeFind", w, cx)),
                        )),
                );
        }
        if tab.view.read(cx).url() == "about:blank" {
            panel = panel.child(self.render_browser_new_tab(cx));
        } else if let Some(error) = &tab.view.read(cx).error {
            panel = panel.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_6()
                    .child(
                        div()
                            .rounded_xl()
                            .border_1()
                            .border_color(self.theme.border)
                            .bg(self.theme.panel)
                            .p_5()
                            .child("This page couldn’t be loaded")
                            .child(div().mt_2().text_size(px(12.)).child(error.clone()))
                            .child(self.button("browser-retry", "Reload page").on_click(
                                cx.listener(|s, _, w, cx| s.browser_action("reload", w, cx)),
                            )),
                    ),
            );
        } else {
            panel = panel.child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(tab.view.clone())
                    .children(self.render_browser_annotation_canvas(cx)),
            );
        }
        if self.browser_panel.menu {
            panel = panel.child(self.render_browser_menu(cx, unified));
        }
        if let Some(dialog) = self.render_browser_dialog(cx) {
            panel = panel.child(dialog);
        }
        panel
    }
}
fn visit_key(raw: &str) -> String {
    if let Ok(mut url) = url::Url::parse(raw) {
        url.set_fragment(None);
        {
            let value = url.to_string();
            value.strip_suffix('/').unwrap_or(&value).into()
        }
    } else {
        raw.into()
    }
}

impl Backchat {
    pub(super) fn poll_browser(&mut self, cx: &mut Context<Self>) {
        self.poll_browser_annotations(cx);
        let requests = if let Some(subscription) = &self.browser_panel.subscription {
            if !self.active.starts_with("draft") {
                subscription.claim(&self.active);
            }
            let mut requests = vec![];
            while let Some(request) = subscription.try_recv() {
                requests.push(request)
            }
            requests
        } else {
            vec![]
        };
        for request in requests {
            self.handle_browser_request(request, cx)
        }
    }
    fn browser_task_snapshot(&self, task: &str, cx: &App) -> Value {
        let tabs=self.browser_panel.buckets.get(task).map(|bucket|bucket.tabs.iter().enumerate().map(|(index,tab)|json!({"index":index,"tab_id":tab.id,"active":index==bucket.active,"url":tab.view.read(cx).url(),"title":tab.view.read(cx).title()})).collect::<Vec<_>>()).unwrap_or_default();
        json!({"active_tab_id":tabs.iter().find(|t|t["active"]==true).map(|t|t["tab_id"].clone()),"tabs":tabs})
    }
    fn handle_browser_request(
        &mut self,
        request: backchat_core::browser_harness::BrowserRequest,
        cx: &mut Context<Self>,
    ) {
        if request.name.starts_with("plugin.") {
            self.handle_browser_plugin_request(request, cx);
            return;
        }
        let backchat_core::browser_harness::BrowserRequest {
            task,
            name,
            arguments,
            reply,
        } = request;
        if self.config["browser"]["enabled"] == false {
            let _ = reply.send(Err("Built-in browser is disabled".into()));
            return;
        }
        let text_result = |value: Value| json!({"content":[{"type":"text","text":value.as_str().map(str::to_owned).unwrap_or_else(||serde_json::to_string_pretty(&value).unwrap())}]});
        if name == "browser_tabs" || name == "browser_close" {
            let action = if name == "browser_close" {
                "close"
            } else {
                arguments["action"].as_str().unwrap_or("list")
            };
            let outcome = (|| -> Result<Value, String> {
                if action == "new" {
                    let raw = arguments["url"].as_str().unwrap_or("about:blank");
                    let url = absolute_browser_url(raw)?;
                    self.open_browser_url_for(&task, &url, cx);
                } else if matches!(action, "select" | "close") {
                    let bucket = self.browser_panel.buckets.get_mut(&task).ok_or_else(|| {
                        if name == "browser_close" {
                            "No in-app browser tab is open for this chat".into()
                        } else if let Some(id) = arguments["tab_id"].as_str() {
                            format!("Browser tab not found: {id}")
                        } else {
                            format!("Browser tab index is out of range: {}", arguments["index"])
                        }
                    })?;
                    let index = if name == "browser_close" {
                        bucket.active
                    } else if let Some(id) = arguments["tab_id"].as_str() {
                        bucket
                            .tabs
                            .iter()
                            .position(|t| t.id == id)
                            .ok_or_else(|| format!("Browser tab not found: {id}"))?
                    } else if let Some(index) = arguments["index"].as_u64() {
                        index as usize
                    } else {
                        return Err("tab_id or index is required".into());
                    };
                    if index >= bucket.tabs.len() {
                        return Err(format!("Browser tab index is out of range: {index}"));
                    }
                    if action == "select" {
                        bucket.active = index
                    } else {
                        bucket.tabs.remove(index);
                        bucket.active = bucket.active.min(bucket.tabs.len().saturating_sub(1));
                    }
                }
                Ok(text_result(self.browser_task_snapshot(&task, cx)))
            })();
            let _ = reply.send(outcome);
            cx.notify();
            return;
        }
        if name == "browser_navigate" {
            let url = match absolute_browser_url(arguments["url"].as_str().unwrap_or("")) {
                Ok(url) => url,
                Err(e) => {
                    let _ = reply.send(Err(e));
                    return;
                }
            };
            let active = self
                .browser_panel
                .buckets
                .get(&task)
                .and_then(|b| b.tabs.get(b.active));
            if let Some(tab) = active {
                tab.view.update(cx, |v, cx| v.navigate(&url, cx));
            } else {
                self.open_browser_url_for(&task, &url, cx)
            }
        }
        let Some(tab) = self
            .browser_panel
            .buckets
            .get(&task)
            .and_then(|b| b.tabs.get(b.active))
        else {
            let _ = reply.send(Err("No in-app browser tab is open for this chat".into()));
            return;
        };
        let id = tab.id.clone();
        let service = self.browser_panel.service.clone().unwrap();
        cx.background_executor()
            .spawn(async move {
                let result = browser_task_operation(&service, &id, &name, &arguments)
                    .map_err(|e| format!("{e:#}"));
                let _ = reply.send(result);
            })
            .detach();
        cx.notify();
    }
}
fn absolute_browser_url(raw: &str) -> Result<String, String> {
    let value = raw.trim();
    if value.is_empty() {
        return Ok("about:blank".into());
    }
    if ["http:", "https:", "file:", "about:"]
        .iter()
        .any(|p| value.to_ascii_lowercase().starts_with(p))
    {
        Ok(value.into())
    } else {
        Err("Browser navigation requires an absolute http(s), file, or about URL".into())
    }
}
fn browser_task_operation(
    service: &BrowserService,
    id: &str,
    name: &str,
    input: &Value,
) -> anyhow::Result<Value> {
    let timeout = Duration::from_secs(30);
    let text = |value: Value| json!({"content":[{"type":"text","text":value.as_str().map(str::to_owned).unwrap_or_else(||serde_json::to_string_pretty(&value).unwrap())}]});
    let evaluate = |expression: String| -> anyhow::Result<Value> {
        let result=service.cdp(id,"Runtime.evaluate",json!({"expression":expression,"returnByValue":true,"awaitPromise":true,"userGesture":true}),timeout)?;
        if let Some(error) = result.get("exceptionDetails") {
            anyhow::bail!(
                "{}",
                error["exception"]["description"]
                    .as_str()
                    .or(error["text"].as_str())
                    .unwrap_or("JavaScript evaluation failed")
            )
        }
        Ok(result["result"]["value"].clone())
    };
    if name == "browser_navigate" {
        let target = absolute_browser_url(input["url"].as_str().unwrap_or(""))
            .map_err(anyhow::Error::msg)?;
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let row = service
                .tabs()
                .into_iter()
                .find(|v| v["id"] == id)
                .ok_or_else(|| anyhow::anyhow!("Browser tab closed during navigation"))?;
            if row["url"].as_str().map(|s| {
                url::Url::parse(s)
                    .map(|u| u.to_string())
                    .unwrap_or(s.to_owned())
            }) == Some(
                url::Url::parse(&target)
                    .map(|u| u.to_string())
                    .unwrap_or(target.clone()),
            ) && row["loading"] != true
            {
                return Ok(text(
                    json!({"tab_id":id,"url":row["url"],"title":row["title"]}),
                ));
            }
            anyhow::ensure!(
                std::time::Instant::now() < deadline,
                "Browser navigation timed out"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    if name == "browser_eval" {
        return Ok(text(evaluate(
            input["expression"].as_str().unwrap_or("").to_owned(),
        )?));
    }
    if name == "browser_screenshot" {
        let screenshot=service.cdp(id,"Page.captureScreenshot",json!({"format":"png","captureBeyondViewport":input["full_page"].as_bool().unwrap_or(false)}),timeout)?;
        let url = service
            .tabs()
            .into_iter()
            .find(|v| v["id"] == id)
            .map(|v| v["url"].clone())
            .unwrap_or(Value::Null);
        return Ok(
            json!({"content":[{"type":"image","mimeType":"image/png","data":screenshot["data"]},{"type":"text","text":json!({"tab_id":id,"url":url}).to_string()}]}),
        );
    }
    let find = r#"function(selector){const raw=String(selector||'').trim();if(!raw)throw new Error('Selector is required');if(raw.startsWith('text=')){const text=raw.slice(5).trim();return Array.from(document.querySelectorAll('body *')).find(node=>node instanceof HTMLElement&&node.innerText.trim()===text)||null;}const match=raw.match(/^(.*):has-text\((["'])(.*?)\2\)$/);if(match){const base=match[1].trim()||'*';const text=match[3];return Array.from(document.querySelectorAll(base)).find(node=>node instanceof HTMLElement&&node.innerText.includes(text))||null;}return document.querySelector(raw);}"#;
    let selector = input
        .get("selector")
        .cloned()
        .unwrap_or(Value::Null)
        .to_string();
    let prefix = format!("const find=({find});const selector={selector};");
    match name {
        "browser_click" => {
            let result = evaluate(format!(
                "(()=>{{{prefix}const element=find(selector);if(!(element instanceof HTMLElement))throw new Error('No element matched: '+selector);element.scrollIntoView({{block:'center',inline:'center'}});element.click();return{{selector,text:element.innerText||element.getAttribute('aria-label')||''}};}})()"
            ))?;
            let label = result["text"].as_str().unwrap_or("");
            Ok(text(json!(format!(
                "Clicked {}{}",
                result["selector"].as_str().unwrap_or(""),
                if label.is_empty() {
                    String::new()
                } else {
                    format!(
                        " ({})",
                        String::from_utf16_lossy(
                            &label.encode_utf16().take(120).collect::<Vec<_>>()
                        )
                    )
                }
            ))))
        }
        "browser_type" => {
            let content = input["text"].as_str().unwrap_or("");
            let submit = input["submit"].as_bool().unwrap_or(false);
            let expression = format!(
                "(()=>{{{prefix}const text={};const submit={submit};const element=find(selector);if(!(element instanceof HTMLInputElement||element instanceof HTMLTextAreaElement||element instanceof HTMLElement&&element.isContentEditable))throw new Error('Element is not editable: '+selector);element.scrollIntoView({{block:'center',inline:'center'}});element.focus();if(element instanceof HTMLInputElement||element instanceof HTMLTextAreaElement){{const proto=element instanceof HTMLInputElement?HTMLInputElement.prototype:HTMLTextAreaElement.prototype;const setter=Object.getOwnPropertyDescriptor(proto,'value')?.set;if(setter)setter.call(element,text);else element.value=text;}}else element.textContent=text;element.dispatchEvent(new InputEvent('input',{{bubbles:true,inputType:'insertText',data:text}}));element.dispatchEvent(new Event('change',{{bubbles:true}}));if(submit){{element.dispatchEvent(new KeyboardEvent('keydown',{{key:'Enter',code:'Enter',bubbles:true}}));element.dispatchEvent(new KeyboardEvent('keyup',{{key:'Enter',code:'Enter',bubbles:true}}));element.closest('form')?.requestSubmit();}}return{{selector,textLength:text.length}};}})()",
                json!(content)
            );
            evaluate(expression)?;
            Ok(text(json!(format!(
                "Typed {} chars into {}{}",
                content.encode_utf16().count(),
                input["selector"].as_str().unwrap_or(""),
                if submit { " and submitted" } else { "" }
            ))))
        }
        "browser_get_text" => {
            let result = evaluate(format!(
                "(()=>{{{prefix}const element=selector?find(selector):document.body;if(!(element instanceof HTMLElement))throw new Error('No element matched: '+selector);return element.innerText||'';}})()"
            ))?;
            let content = result.as_str().unwrap_or("");
            let max = input["max_chars"].as_u64().unwrap_or(30000) as usize;
            let units = content.encode_utf16().collect::<Vec<_>>();
            let output = if units.len() > max {
                format!(
                    "{}\n\n...[truncated; {} more chars]",
                    String::from_utf16_lossy(&units[..max]),
                    units.len() - max
                )
            } else if content.is_empty() {
                "(empty)".into()
            } else {
                content.into()
            };
            Ok(text(json!(output)))
        }
        _ => anyhow::bail!("Unknown browser tool {name}"),
    }
}

impl Backchat {
    pub(super) fn render_browser_data_panel(&self, cx: &Context<Self>) -> AnyElement {
        let Some(kind) = self.browser_panel.data_panel.as_deref() else {
            return div().into_any_element();
        };
        let l = self.layout();
        let t = self.theme;
        let (title, description) = match kind {
            "downloads" => ("Downloads", "Files downloaded by the in-app browser."),
            "credentials" => (
                "Passwords and autofill",
                "Saved credentials stay in the main process and are only filled after you choose them.",
            ),
            "import" => (
                "Import cookies and passwords",
                "Import from an installed browser profile. Exported cookie or password files are not accepted.",
            ),
            _ => (
                "Clear browsing data",
                "Choose what to remove from this browser profile.",
            ),
        };
        let mut body = div()
            .w(px(l.px(448.)))
            .max_w(relative(0.95))
            .rounded(px(l.composer.radius))
            .bg(t.surface.raised)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .p(px(l.px(16.)))
                    .border_b_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                            .child(
                                self.button("browser-data-dismiss", "×")
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.browser_panel.data_panel = None;
                                        cx.notify()
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .mt(px(l.px(6.)))
                            .text_size(px(l.type_scale.caption))
                            .text_color(t.text.muted)
                            .child(description),
                    ),
            );
        let mut content = div()
            .id("browser-data-content")
            .max_h(px(l.px(288.)))
            .overflow_y_scroll()
            .p(px(l.px(12.)))
            .text_size(px(l.type_scale.caption));
        match kind{
   "downloads"=>{if self.browser_panel.downloads.is_empty(){content=content.child(div().p(px(l.px(20.))).text_center().text_color(t.text.muted).child("No downloads yet."));}for row in &self.browser_panel.downloads{let path=PathBuf::from(row["savePath"].as_str().unwrap_or(""));let id=row["id"].as_str().unwrap_or("").to_owned();content=content.child(div().flex().items_center().gap(px(l.px(8.))).px(px(l.px(8.))).py(px(l.px(8.))).rounded(px(l.control.radius)).child(icon("download.svg",l.px(16.)).text_color(t.text.subtle)).child(div().flex_1().min_w_0().child(div().truncate().child(row["fileName"].as_str().unwrap_or("download").to_owned())).child(div().text_size(px(l.px(11.))).text_color(t.text.muted).child(row["state"].as_str().unwrap_or("").to_owned()))).child(self.button(format!("browser-download-reveal-{id}"),"Show").on_click(cx.listener(move|_,_,_,cx|cx.reveal_path(&path)))));}},
   "credentials"=>content=content.child(div().p(px(l.px(20.))).text_center().text_color(t.text.muted).child("No saved passwords in this browser profile.")),
   "import"=>content=content.child(div().p(px(l.px(12.))).rounded(px(l.composer.radius)).border_1().border_color(t.border).child(div().font_weight(FontWeight::MEDIUM).child("System browser profiles")).child(div().mt(px(l.px(6.))).text_color(t.text.muted).line_height(px(l.px(20.))).child("Profile migration is scoped to local browser data and will never read an exported file."))).child(div().mt(px(l.px(12.))).text_color(t.text.muted).child("Install or sign in to a supported browser first, then run the migration from this panel.")),
   _=>for(key,label)in[("history","Browsing history"),("cookies","Cookies and site data"),("cache","Cached images and files"),("passwords","Saved passwords")]{let selected=self.browser_panel.clear_kinds.contains(key);content=content.child(self.button(format!("browser-clear-kind-{key}"),"").w_full().justify_start().gap(px(l.px(8.))).child(div().size(px(l.px(14.))).rounded(px(l.px(3.))).border_1().border_color(t.border).when(selected,|d|d.bg(t.brand)).text_size(px(l.px(10.))).flex().items_center().justify_center().child(if selected{"✓"}else{""})).child(label).on_click(cx.listener(move|s,_,_,cx|{if !s.browser_panel.clear_kinds.remove(key){s.browser_panel.clear_kinds.insert(key.into());}cx.notify()})));}
  }
        body = body.child(content);
        if kind == "import" || kind == "clearData" {
            let mut footer = div()
                .flex()
                .justify_end()
                .gap(px(l.px(8.)))
                .p(px(l.px(12.)))
                .border_t_1()
                .border_color(t.border)
                .child(
                    self.button(
                        "browser-data-cancel",
                        if kind == "import" { "Close" } else { "Cancel" },
                    )
                    .border_1()
                    .border_color(t.border)
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.browser_panel.data_panel = None;
                        cx.notify()
                    })),
                );
            if kind == "clearData" {
                footer = footer.child(
                    self.button("browser-data-clear", "Clear data")
                        .when(self.browser_panel.clear_kinds.is_empty(), |d| {
                            d.opacity(0.4)
                        })
                        .on_click(cx.listener(|s, _, _, cx| s.clear_selected_browser_data(cx))),
                );
            }
            body = body.child(footer)
        }
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000066))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.browser_panel.data_panel = None;
                    cx.notify()
                }),
            )
            .child(body)
            .into_any_element()
    }
    fn clear_selected_browser_data(&mut self, cx: &mut Context<Self>) {
        if self.browser_panel.clear_kinds.is_empty() {
            return;
        }
        let Some(service) = self.browser_panel.service.clone() else {
            return;
        };
        let kinds = self.browser_panel.clear_kinds.clone();
        let id = self.browser_tab().map(|t| t.id.clone());
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    service
                        .clear_profile_data(kinds.contains("cache"), kinds.contains("cookies"))?;
                    if kinds.contains("history") {
                        if let Some(id) = id {
                            service.cdp(
                                &id,
                                "Page.resetNavigationHistory",
                                json!({}),
                                Duration::from_secs(10),
                            )?;
                        }
                    }
                    Ok::<_, anyhow::Error>(())
                })
                .await;
            weak.update(cx, |s, cx| {
                match result {
                    Ok(()) => {
                        s.browser_panel.data_panel = None;
                        s.notice = Some("Browsing data cleared".into());
                    }
                    Err(e) => s.notice = Some(format!("Could not clear browsing data: {e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Backchat {
    pub(crate) fn browser_test_descriptor(&self) -> Option<Value> {
        self.browser_panel
            .harness
            .as_ref()
            .map(|h| h.descriptor(&self.browser_key()))
    }
}

impl Backchat {
    fn handle_browser_plugin_request(
        &mut self,
        request: backchat_core::browser_harness::BrowserRequest,
        cx: &mut Context<Self>,
    ) {
        let backchat_core::browser_harness::BrowserRequest {
            name,
            arguments: p,
            reply,
            ..
        } = request;
        let method = name.strip_prefix("plugin.").unwrap_or("");
        let key = "__browser_plugin";
        if let Some(subscription) = &self.browser_panel.subscription {
            subscription.claim(key);
        }
        let id = p["tabId"].as_str().unwrap_or("").to_owned();
        let info = |tab: &Tab, cx: &App| {
            let view = tab.view.read(cx);
            let mut row = json!({"id":tab.id});
            if !view.url().is_empty() {
                row["url"] = json!(view.url());
            }
            if !view.title().is_empty() {
                row["title"] = json!(view.title());
            }
            row
        };
        let result: Option<anyhow::Result<Value>> = match method {
            "clipboardReadText" => Some(Ok(json!(
                cx.read_from_clipboard()
                    .and_then(|c| c.text())
                    .unwrap_or_default()
            ))),
            "clipboardWriteText" => {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    p["text"].as_str().unwrap_or("").to_owned(),
                ));
                Some(Ok(Value::Null))
            }
            "list" => Some(Ok(json!(
                self.browser_panel
                    .buckets
                    .get(key)
                    .map(|b| b.tabs.iter().map(|t| info(t, cx)).collect::<Vec<_>>())
                    .unwrap_or_default()
            ))),
            "create" => {
                self.open_browser_url_for(key, "about:blank", cx);
                Some(
                    if let Some(tab) = self
                        .browser_panel
                        .buckets
                        .get(key)
                        .and_then(|b| b.tabs.last())
                    {
                        tab.view.update(cx, |v, cx| {
                            v.command(
                                json!({"op":"resize","width":p["width"],"height":p["height"]}),
                                cx,
                            )
                        });
                        Ok(info(tab, cx))
                    } else {
                        Err(anyhow::anyhow!("Browser tab creation failed"))
                    },
                )
            }
            "close" => {
                Some((|| {
                    let bucket = self.browser_panel.buckets.get_mut(key).ok_or_else(|| {
                        anyhow::anyhow!("tabs.get could not find tab id \"{id}\"")
                    })?;
                    let index = bucket.tabs.iter().position(|t| t.id == id).ok_or_else(|| {
                        anyhow::anyhow!("tabs.get could not find tab id \"{id}\"")
                    })?;
                    bucket.tabs.remove(index);
                    if let Some(window) = self.browser_panel.plugin_windows.remove(&id) {
                        let _ = window.update(cx, |_, w, _| w.remove_window());
                    }
                    bucket.active = bucket.active.min(bucket.tabs.len().saturating_sub(1));
                    self.browser_panel.plugin_dialogs.remove(&id);
                    self.browser_panel.plugin_logs.remove(&id);
                    Ok(Value::Null)
                })())
            }
            "select" => {
                if let Some(bucket) = self.browser_panel.buckets.get_mut(key) {
                    if let Some(index) = bucket.tabs.iter().position(|t| t.id == id) {
                        bucket.active = index;
                    }
                }
                Some(Ok(Value::Null))
            }
            "devLogs" => Some(Ok(json!(
                self.browser_panel
                    .plugin_logs
                    .get(&id)
                    .cloned()
                    .unwrap_or_default()
            ))),
            "getDialog" => Some(Ok(self
                .browser_panel
                .plugin_dialogs
                .get(&id)
                .cloned()
                .unwrap_or(Value::Null))),
            "acceptDialog" | "dismissDialog" => Some((|| {
                anyhow::ensure!(
                    self.browser_panel.plugin_dialogs.remove(&id).is_some(),
                    "No JavaScript dialog is active"
                );
                let service = self
                    .browser_panel
                    .service
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("Browser unavailable"))?;
                service.send(json!({"op":"dialogResponse","tab":id,"accept":method=="acceptDialog","text":p["promptText"]}))?;
                Ok(Value::Null)
            })()),
            "getVisibility" => {
                self.browser_panel
                    .plugin_windows
                    .retain(|_, w| w.update(cx, |_, _, _| ()).is_ok());
                Some(Ok(json!(!self.browser_panel.plugin_windows.is_empty())))
            }
            "setVisibility" => {
                Some((|| {
                    if p["visible"] == false {
                        for (_, window) in self.browser_panel.plugin_windows.drain() {
                            let _ = window.update(cx, |_, w, _| w.remove_window());
                        }
                    } else {
                        let tabs = self
                            .browser_panel
                            .buckets
                            .get(key)
                            .map(|b| {
                                b.tabs
                                    .iter()
                                    .map(|t| (t.id.clone(), t.view.clone()))
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        for (id, view) in tabs {
                            if self.browser_panel.plugin_windows.get(&id).is_some_and(|w| {
                                w.update(cx, |_, w, _| w.activate_window()).is_ok()
                            }) {
                                continue;
                            }
                            let bounds = Bounds::centered(None, size(px(1280.), px(720.)), cx);
                            let window = cx.open_window(
                                WindowOptions {
                                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                                    titlebar: Some(TitlebarOptions {
                                        title: Some("Backchat Browser".into()),
                                        ..Default::default()
                                    }),
                                    ..Default::default()
                                },
                                move |w, cx| {
                                    w.focus(&view.read(cx).focus);
                                    view
                                },
                            )?;
                            self.browser_panel.plugin_windows.insert(id, window);
                        }
                    }
                    Ok(Value::Null)
                })())
            }
            "setViewport" | "resetViewport" => {
                if let Some(bucket) = self.browser_panel.buckets.get(key) {
                    for tab in &bucket.tabs {
                        tab.view.update(cx, |v, cx| {
                            v.command(
                                json!({"op":"resize","width":p["width"],"height":p["height"]}),
                                cx,
                            )
                        });
                        if let Some(window) = self.browser_panel.plugin_windows.get(&tab.id) {
                            let _ = window.update(cx, |_, w, _| {
                                w.resize(size(
                                    px(p["width"].as_f64().unwrap_or(1280.) as f32),
                                    px(p["height"].as_f64().unwrap_or(720.) as f32),
                                ))
                            });
                        }
                    }
                }
                Some(Ok(Value::Null))
            }
            _ => None,
        };
        if let Some(result) = result {
            let _ = reply.send(result.map_err(|e| e.to_string()));
            cx.notify();
            return;
        }
        let Some(service) = self.browser_panel.service.clone() else {
            let _ = reply.send(Err("Browser is unavailable".into()));
            return;
        };
        let method = method.to_owned();
        cx.background_executor()
            .spawn(async move {
                let result =
                    backchat_core::browser_plugin::native_operation(&service, &id, &method, &p)
                        .map_err(|e| e.to_string());
                let _ = reply.send(result);
            })
            .detach();
        cx.notify();
    }
}

impl Backchat {
    pub(crate) fn browser_plugin_test_descriptor(&self) -> Option<Value> {
        backchat_core::browser_plugin::BrowserPlugin::shared(&self.root)
            .ok()
            .map(|p| p.descriptor())
    }
}

impl Backchat {
    pub(super) fn render_browser_side_content(&self, cx: &Context<Self>) -> Stateful<Div> {
        self.render_browser_panel_inner(cx, true)
            .w_full()
            .min_w_0()
            .h_auto()
            .flex_1()
            .min_h_0()
            .border_l_0()
    }
}

impl Backchat {
    pub(super) fn select_browser_native_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(bucket) = self.browser_panel.buckets.get_mut(&self.browser_key()) {
            if let Some(index) = bucket.tabs.iter().position(|t| t.id == id) {
                bucket.active = index;
                self.browser_panel.visible = true;
                cx.notify();
                return;
            }
        }
        if let Some(row) = self
            .side_tabs_snapshot()
            .into_iter()
            .find(|r| r["browserTabId"] == id)
        {
            let url = row["payload"].as_str().unwrap_or("about:blank");
            self.browser_panel.restoring_side = row["id"].as_str().map(str::to_owned);
            self.open_browser_url_for(&self.browser_key(), url, cx);
            self.browser_panel.restoring_side = None;
        }
    }
    pub(super) fn close_browser_native_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        for bucket in self.browser_panel.buckets.values_mut() {
            bucket.tabs.retain(|t| t.id != id);
            bucket.active = bucket.active.min(bucket.tabs.len().saturating_sub(1));
        }
        cx.notify();
    }
}
