use super::*;
use backchat_core::{annotations as model, browser_picker::BrowserPicker};
use std::sync::Arc;
#[derive(Default)]
pub(super) struct AnnotationState {
    pub tab: String,
    session: String,
    pub picker: Option<Arc<BrowserPicker>>,
    generation: u64,
    busy: bool,
    hover_busy: bool,
    hover: Value,
    pending: Option<Point<Pixels>>,
    start: Option<Point<Pixels>>,
    point: Option<Point<Pixels>>,
    snapshot: Option<Arc<RenderImage>>,
    values: HashMap<String, Vec<Value>>,
    captures: HashMap<String, Vec<PathBuf>>,
    editor: Option<Editor>,
    list: Option<(String, Vec<Value>, bool)>,
}
struct Editor {
    response: bool,
    session: String,
    id: String,
    comment: Entity<TextInput>,
    styles: Vec<(&'static str, Entity<TextInput>)>,
    details: bool,
    rect: Bounds<Pixels>,
}
impl Backchat {
    pub(in crate::app) fn annotation_badge(&self, index: u64) -> AnyElement {
        let color: Rgba = self.theme.feedback.info.into();
        let border = Rgba {
            r: color.r * 0.84 + 0.16,
            g: color.g * 0.84 + 0.16,
            b: color.b * 0.84 + 0.16,
            a: color.a,
        };
        div()
            .relative()
            .size(px(24.))
            .flex_shrink_0()
            .child(
                icon("annotation-badge-fill.svg", 24.)
                    .absolute()
                    .inset_0()
                    .text_color(self.theme.feedback.info),
            )
            .child(
                icon("message-circle.svg", 24.)
                    .absolute()
                    .inset_0()
                    .text_color(border),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .top(px(-1.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(0xffffff))
                    .child(index.to_string()),
            )
            .into_any_element()
    }

    pub(in crate::app) fn prompt_annotations(&self, session: &str) -> Vec<Value> {
        self.browser_panel
            .annotation
            .values
            .get(session)
            .cloned()
            .unwrap_or_default()
    }
    pub(in crate::app) fn add_prompt_annotation(
        &mut self,
        session: &str,
        annotation: Value,
        cx: &mut Context<Self>,
    ) {
        self.add_response_annotation(session, annotation);
        cx.notify();
    }
    pub(in crate::app) fn clear_prompt_annotations(&mut self, session: &str) {
        self.browser_panel.annotation.values.remove(session);
        self.browser_panel.annotation.captures.remove(session);
        self.browser_panel.annotation.list = None;
        self.browser_panel.annotation.editor = None;
    }
    pub(in crate::app) fn annotated_prompt_text(&self, session: &str, text: &str) -> String {
        model::compose(text, &self.prompt_annotations(session))
    }
    pub(super) fn cancel_browser_annotation(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.browser_panel.annotation;
        if let Some(picker) = state.picker.take() {
            picker.cancel();
        }
        state.generation += 1;
        state.busy = false;
        state.hover_busy = false;
        state.pending = None;
        state.start = None;
        state.point = None;
        state.hover = Value::Null;
        state.snapshot = None;
        cx.notify();
    }
    pub(super) fn toggle_browser_annotation(&mut self, cx: &mut Context<Self>) {
        if self.browser_panel.annotation.picker.is_some() {
            self.cancel_browser_annotation(cx);
            return;
        }
        if self.active.starts_with("draft") {
            return;
        }
        let Some(tab) = self.browser_tab() else {
            return;
        };
        let id = tab.id.clone();
        let snapshot = tab.view.read(cx).snapshot();
        let Some(service) = self.browser_panel.service.clone() else {
            return;
        };
        let picker = Arc::new(BrowserPicker::new(service, id.clone()));
        let state = &mut self.browser_panel.annotation;
        state.generation += 1;
        let generation = state.generation;
        state.tab = id;
        state.session = self.active.clone();
        state.busy = true;
        let worker = picker.clone();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { worker.begin() })
                .await;
            weak.update(cx, |s, cx| {
                if s.browser_panel.annotation.generation != generation {
                    picker.cancel();
                    return;
                }
                match result {
                    Ok(()) => {
                        s.browser_panel.annotation.picker = Some(picker);
                        s.browser_panel.annotation.snapshot = snapshot;
                        s.browser_panel.annotation.busy = false;
                    }
                    Err(e) => {
                        s.cancel_browser_annotation(cx);
                        s.notice = Some(format!("Couldn't start page annotation: {e:#}"));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
    pub(super) fn poll_browser_annotations(&mut self, cx: &mut Context<Self>) {
        if self.browser_panel.annotation.picker.is_some()
            && (self.browser_panel.annotation.session != self.active
                || self
                    .browser_tab()
                    .is_none_or(|t| t.id != self.browser_panel.annotation.tab))
        {
            self.cancel_browser_annotation(cx);
        }
        if let Some(paths) = self.browser_panel.annotation.captures.get(&self.active) {
            for path in paths {
                if !self.attachments.contains(path) {
                    self.attachments.push(path.clone());
                }
            }
        }
        let state = &mut self.browser_panel.annotation;
        if state.busy || state.hover_busy {
            return;
        }
        let (Some(point), Some(picker)) = (state.pending.take(), state.picker.clone()) else {
            return;
        };
        state.hover_busy = true;
        let generation = state.generation;
        cx.spawn(async move |weak, cx| {
            let result =
                cx.background_executor()
                    .spawn(async move {
                        picker.hover(f32::from(point.x) as f64, f32::from(point.y) as f64)
                    })
                    .await;
            weak.update(cx, |s, cx| {
                let state = &mut s.browser_panel.annotation;
                if state.generation == generation && !state.busy {
                    state.hover_busy = false;
                    if let Ok(hover) = result {
                        state.hover = hover;
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
    fn annotation_point(&self, position: Point<Pixels>, cx: &App) -> Point<Pixels> {
        self.browser_tab().map(|t| t.view.read(cx).view_to_document(position)).unwrap_or(position)
    }
    fn commit_browser_annotation(&mut self, end: Point<Pixels>, cx: &mut Context<Self>) {
        let state = &mut self.browser_panel.annotation;
        let Some(picker) = state.picker.clone() else {
            return;
        };
        if state.busy {
            return;
        }
        let start = state.start.take().unwrap_or(end);
        let gesture = model::gesture(
            &json!({"x":f32::from(start.x),"y":f32::from(start.y)}),
            &json!({"x":f32::from(end.x),"y":f32::from(end.y)}),
            6.,
        );
        let region = gesture["kind"] == "region";
        state.busy = true;
        state.pending = None;
        let generation = state.generation;
        let session = state.session.clone();
        let attach = self.config["browser"]["annotation_screenshots"] != "never";
        let captures = self.root.join("captures");
        let again = picker.clone();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let result = if region {
                        picker.capture_region(&gesture["rect"])?
                    } else {
                        if picker
                            .hover(f32::from(end.x) as f64, f32::from(end.y) as f64)?
                            .is_null()
                        {
                            return Ok(None);
                        }
                        picker.commit()?
                    };
                    if result.is_null() {
                        return Ok(None);
                    }
                    let details = &result[if region { "region" } else { "element" }];
                    let mut path = None;
                    let name = if attach {
                        let prefix = if region {
                            "page-region".into()
                        } else {
                            format!(
                                "page-element-{}",
                                details["tag_name"].as_str().unwrap_or("element")
                            )
                        };
                        let name =
                            format!("{prefix}-{}.png", chrono::Utc::now().timestamp_millis());
                        use base64::Engine;
                        let bytes = base64::engine::general_purpose::STANDARD
                            .decode(result["screenshotData"].as_str().unwrap_or(""))?;
                        std::fs::create_dir_all(&captures)?;
                        let saved = captures.join(&name);
                        std::fs::write(&saved, bytes)?;
                        path = Some(saved);
                        name
                    } else {
                        String::new()
                    };
                    let value = model::build(
                        &Uuid::new_v4().to_string(),
                        &session,
                        details,
                        &name,
                        region,
                    );
                    Ok::<_, anyhow::Error>(Some((session, value, path)))
                })
                .await;
            weak.update(cx, |s, cx| {
                if s.browser_panel.annotation.generation != generation {
                    return;
                }
                match result {
                    Ok(Some((session, value, path))) => {
                        s.browser_panel
                            .annotation
                            .values
                            .entry(session.clone())
                            .or_default()
                            .push(value);
                        if let Some(path) = path {
                            s.browser_panel
                                .annotation
                                .captures
                                .entry(session.clone())
                                .or_default()
                                .push(path.clone());
                            if s.active == session {
                                s.attachments.push(path);
                            }
                        }
                        s.notice = Some(
                            if region {
                                "Page region added to prompt"
                            } else {
                                "Page element added to prompt"
                            }
                            .into(),
                        );
                    }
                    Ok(None) => {}
                    Err(e) => {
                        s.notice = Some(format!("Could not annotate browser page: {e:#}"));
                        s.cancel_browser_annotation(cx);
                        return;
                    }
                }
                s.browser_panel.annotation.busy = false;
                s.browser_panel.annotation.hover_busy = false;
                s.browser_panel.annotation.hover = Value::Null;
                s.browser_panel.annotation.point = None;
                let reopen = again.clone();
                cx.spawn(async move |weak, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { reopen.begin() })
                        .await;
                    weak.update(cx, |s, cx| {
                        if s.browser_panel.annotation.generation == generation {
                            if let Err(e) = result {
                                s.notice = Some(format!("Could not resume page annotation: {e:#}"));
                                s.cancel_browser_annotation(cx);
                            } else {
                                s.browser_panel.annotation.snapshot =
                                    s.browser_tab().and_then(|t| t.view.read(cx).snapshot());
                            }
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
    pub(super) fn render_browser_annotation_canvas(
        &self,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let tab = self.browser_tab()?;
        let state = &self.browser_panel.annotation;
        let picking = state.picker.is_some() && state.tab == tab.id;
        let values = self.prompt_annotations(&self.active);
        let markers = model::markers(&values, tab.view.read(cx).url());
        if !picking && markers.as_array().is_none_or(Vec::is_empty) {
            return None;
        }
        let color = rgb(0x3b82f6).into();
        let mut layer = div().absolute().inset_0();
        let view = tab.view.read(cx);
        let paint_rect = |rect: &Value| {
            let rect = view.document_rect_in_surface(Bounds::new(
                point(px(n(&rect["x"])),px(n(&rect["y"]))),
                size(px(n(&rect["width"])),px(n(&rect["height"])))));
            json!({"x":f32::from(rect.origin.x),"y":f32::from(rect.origin.y),"width":f32::from(rect.size.width),"height":f32::from(rect.size.height)})
        };
        if picking {
            let mut overlay = div()
                .id("browser-annotation-canvas")
                .absolute()
                .inset_0()
                .cursor(CursorStyle::Crosshair)
                .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                    let p = s.annotation_point(e.position, cx);
                    let state = &mut s.browser_panel.annotation;
                    state.pending = Some(p);
                    state.point = Some(p);
                    cx.notify()
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, e: &MouseDownEvent, _, cx| {
                        let p = s.annotation_point(e.position, cx);
                        s.browser_panel.annotation.start = Some(p);
                        s.browser_panel.annotation.point = Some(p);
                        cx.stop_propagation();
                        cx.notify()
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|s, e: &MouseUpEvent, _, cx| {
                        let p = s.annotation_point(e.position, cx);
                        s.commit_browser_annotation(p, cx);
                        cx.stop_propagation()
                    }),
                );
            if let Some(snapshot) = &state.snapshot {
                let rect = view.page_bounds_in_surface();
                overlay = overlay.child(img(snapshot.clone()).absolute().left(rect.left()).top(rect.top()).w(rect.size.width).h(rect.size.height));
            }
            let rect = if let (Some(start), Some(end)) = (state.start, state.point) {
                model::gesture(
                    &json!({"x":f32::from(start.x),"y":f32::from(start.y)}),
                    &json!({"x":f32::from(end.x),"y":f32::from(end.y)}),
                    6.,
                )["rect"]
                    .clone()
            } else {
                Value::Null
            };
            let region = !rect.is_null();
            let rect = if region {
                rect
            } else {
                state.hover["rect"].clone()
            };
            if rect.is_object() {
                overlay = overlay.child(
                    rect_box(&paint_rect(&rect), color)
                        .when(region, |d| d.border_dashed())
                        .child(
                            div()
                                .absolute()
                                .right_1()
                                .top_1()
                                .size(px(20.))
                                .rounded_full()
                                .bg(color)
                                .text_color(rgb(0xffffff))
                                .text_size(px(10.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child("1"),
                        )
                        .when(!region, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top(px(-24.))
                                    .max_w(px(420.))
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded_sm()
                                    .bg(color)
                                    .text_color(rgb(0xffffff))
                                    .text_size(px(10.))
                                    .child(state.hover["label"].as_str().unwrap_or("").to_owned()),
                            )
                        }),
                );
            }
            layer = layer.child(overlay);
        }
        for marker in markers.as_array().into_iter().flatten() {
            let id = marker["annotation"]["id"].as_str().unwrap_or("").to_owned();
            let rect = marker["rect"].clone();
            let index = marker["index"].as_u64().unwrap_or(1);
            layer = layer.child(
                rect_box(&paint_rect(&rect), color)
                    .when(marker["kind"] == "region", |d| d.border_dashed())
                    .child(
                        self.button(format!("browser-annotation-marker-{id}"), "")
                            .child(self.annotation_badge(index))
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .absolute()
                            .right(px(-12.))
                            .top(px(-12.))
                            .size(px(24.))
                            .p_0()
                            .text_color(rgb(0xffffff))
                            .text_size(px(10.))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.edit_browser_annotation(&id, w, cx)
                            })),
                    ),
            );
        }
        Some(layer.into_any_element())
    }
    pub(in crate::app) fn add_response_annotation(&mut self, destination: &str, annotation: Value) {
        let values = self
            .browser_panel
            .annotation
            .values
            .entry(destination.into())
            .or_default();
        if let Some(old) = values.iter_mut().find(|v| v["id"] == annotation["id"]) {
            *old = annotation;
        } else {
            values.push(annotation);
        }
    }
    pub(in crate::app) fn edit_response_annotation(
        &mut self,
        destination: &str,
        id: &str,
        rect: Bounds<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(value) = self
            .prompt_annotations(destination)
            .into_iter()
            .find(|v| v["id"] == id)
        else {
            return;
        };
        self.open_annotation_editor(destination.to_owned(), id, value, rect, w, cx);
    }
    fn edit_browser_annotation(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(value) = self
            .prompt_annotations(&self.active)
            .into_iter()
            .find(|v| v["id"] == id)
        else {
            return;
        };
        let details = value
            .get("browser")
            .or(value.get("browser_region"))
            .unwrap_or(&Value::Null);
        let rect = Bounds::new(
            point(px(n(&details["rect"]["x"])), px(n(&details["rect"]["y"]))),
            size(px(n(&details["rect"]["width"])),px(n(&details["rect"]["height"]))),
        );
        let rect = self.browser_tab().map(|t| t.view.read(cx).document_rect_to_view(rect)).unwrap_or(rect);
        self.open_annotation_editor(self.active.clone(), id, value, rect, w, cx);
    }
    fn open_annotation_editor(
        &mut self,
        session: String,
        id: &str,
        value: Value,
        rect: Bounds<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let comment = cx.new(|cx| {
            let mut input = TextInput::new("Add a comment…", true, cx);
            input.min_height = 28.;
            input.line_height = 24.;
            input.enter_inserts_newline = true;
            input.foreground = self.theme.fg;
            input.hint = self.theme.subtle;
            input.set_text(value["comment"].as_str().unwrap_or("").to_owned(), cx);
            input
        });
        cx.subscribe_in(&comment, w, |s, _, event, w, cx| match event {
            InputEvent::Submit { .. } => {
                if s.browser_panel
                    .annotation
                    .editor
                    .as_ref()
                    .is_some_and(|e| !e.comment.read(cx).text().trim().is_empty() || e.details)
                {
                    s.save_browser_annotation(w, cx)
                }
            }
            InputEvent::Changed(text) => {
                if let Some(e) = &s.browser_panel.annotation.editor {
                    e.comment.update(cx, |i, cx| {
                        i.min_height = if text.trim().is_empty() { 28. } else { 64. };
                        cx.notify();
                    });
                }
                cx.notify();
            }
            InputEvent::Escape => s.cancel_annotation_editor(w, cx),
            _ => {}
        })
        .detach();
        let draft = model::style_draft(&value["browser"]);
        let styles = if value["browser"].is_object() {
            model::STYLE_PROPERTIES
                .into_iter()
                .map(|key| {
                    (
                        key,
                        cx.new(|cx| {
                            let mut input = TextInput::new("", false, cx);
                            input.font_size = 12.;
                            input.foreground = self.theme.fg;
                            input.hint = self.theme.subtle;
                            input.set_text(draft[key].as_str().unwrap_or("").to_owned(), cx);
                            input
                        }),
                    )
                })
                .collect()
        } else {
            vec![]
        };
        w.focus(&comment.read(cx).focus);
        self.browser_panel.annotation.editor = Some(Editor {
            response: !matches!(
                value["kind"].as_str(),
                Some("browser_element" | "browser_region")
            ),
            session,
            id: id.into(),
            comment,
            styles,
            details: false,
            rect,
        });
        cx.notify();
    }
    fn remove_browser_annotation(&mut self, id: &str, cx: &mut Context<Self>) {
        let state = &mut self.browser_panel.annotation;
        let session = state
            .editor
            .as_ref()
            .map(|e| e.session.clone())
            .or_else(|| state.list.as_ref().map(|(session, _, _)| session.clone()))
            .unwrap_or_else(|| self.active.clone());
        if let Some(values) = state.values.get_mut(&session) {
            let name = values
                .iter()
                .find(|v| v["id"] == id)
                .and_then(|v| {
                    v["browser"]["screenshot_name"]
                        .as_str()
                        .or(v["browser_region"]["screenshot_name"].as_str())
                })
                .unwrap_or("")
                .to_owned();
            values.retain(|v| v["id"] != id);
            if !name.is_empty() {
                self.attachments
                    .retain(|p| p.file_name().is_none_or(|s| s != name.as_str()));
                if let Some(paths) = state.captures.get_mut(&session) {
                    paths.retain(|p| p.file_name().is_none_or(|s| s != name.as_str()));
                }
            }
        }
        state.editor = None;
        state.list = None;
        cx.notify();
    }
    fn focus_annotation_destination(&self, session: &str, w: &mut Window, cx: &App) {
        if !self.focus_side_composer(session, w, cx) && session == self.active {
            w.focus(&self.input.read(cx).focus);
        }
    }
    fn cancel_annotation_editor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.browser_panel.annotation.editor.take() {
            if editor.response {
                self.focus_annotation_destination(&editor.session, w, cx);
            }
        }
        cx.notify();
    }
    fn save_browser_annotation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.browser_panel.annotation.editor.take() else {
            return;
        };
        if let Some(value) = self
            .browser_panel
            .annotation
            .values
            .get_mut(&editor.session)
            .into_iter()
            .flatten()
            .find(|v| v["id"] == editor.id)
        {
            value["comment"] = json!(editor.comment.read(cx).text().trim());
            if value["browser"].is_object() {
                let draft = Value::Object(
                    editor
                        .styles
                        .iter()
                        .map(|(k, i)| (k.to_string(), json!(i.read(cx).text())))
                        .collect(),
                );
                value["browser"]["style_changes"] = model::style_changes(&value["browser"], &draft);
            }
        }
        if editor.response {
            self.focus_annotation_destination(&editor.session, w, cx);
        }
        cx.notify();
    }
    pub(in crate::app) fn render_prompt_annotations(
        &self,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        self.render_prompt_annotations_for(&self.active, cx)
    }
    pub(in crate::app) fn render_prompt_annotations_for(
        &self,
        session: &str,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let values = self.prompt_annotations(session);
        (!values.is_empty()).then(|| self.annotation_strip(session.to_owned(), values, true, cx))
    }
    pub(in crate::app) fn render_sent_annotations(
        &self,
        annotations: &[Value],
        cx: &Context<Self>,
    ) -> AnyElement {
        self.annotation_strip(self.active.clone(), annotations.to_vec(), false, cx)
    }
    fn annotation_strip(
        &self,
        session: String,
        values: Vec<Value>,
        removable: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let count = values.len();
        let browser = values.iter().all(|v| {
            matches!(
                v["kind"].as_str(),
                Some("browser_element" | "browser_region")
            )
        });
        let label = format!(
            "{count} {}{}",
            if browser && removable {
                "page annotation"
            } else {
                "annotation"
            },
            if count == 1 { "" } else { "s" }
        );
        div()
            .flex()
            .items_start()
            .child(
                self.button(
                    format!(
                        "annotation-strip-{}-{removable}",
                        values
                            .first()
                            .and_then(|v| v["id"].as_str())
                            .unwrap_or("none")
                    ),
                    "",
                )
                .h(px(28.))
                .px(px(10.))
                .gap(px(6.))
                .rounded_lg()
                .border_1()
                .border_color(self.theme.border)
                .text_size(px(12.))
                .text_color(self.theme.muted)
                .child(icon(
                    if browser {
                        "scan-search.svg"
                    } else {
                        "message-square-text.svg"
                    },
                    14.,
                ))
                .child(label)
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.browser_panel.annotation.list =
                        Some((session.clone(), values.clone(), removable));
                    cx.notify()
                })),
            )
            .into_any_element()
    }
    fn annotation_popover(
        &self,
        values: &[Value],
        removable: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let l = self.layout();
        let mut list = div()
            .id("annotation-list")
            .max_h(px(288.))
            .overflow_y_scroll();
        for (index, value) in values.iter().enumerate() {
            let id = value["id"].as_str().unwrap_or("").to_owned();
            let summary = model::summary(value);
            let name = value["browser"]["screenshot_name"]
                .as_str()
                .or(value["browser_region"]["screenshot_name"].as_str())
                .unwrap_or("");
            let path = self.root.join("captures").join(name);
            let mut detail = div().flex_1().min_w_0();
            if !name.is_empty() && path.is_file() {
                detail = detail.child(
                    img(path)
                        .w(px(96.))
                        .h(px(64.))
                        .object_fit(ObjectFit::Cover)
                        .rounded_md()
                        .border_1()
                        .border_color(t.border)
                        .mb_2(),
                );
            }
            detail = detail
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(t.subtle)
                        .child(summary["sourceLabel"].as_str().unwrap_or("").to_owned()),
                )
                .child(
                    div()
                        .mt(px(2.))
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .child(summary["primaryText"].as_str().unwrap_or("").to_owned()),
                );
            if summary["sourceUrl"].is_string() {
                detail = detail.child(
                    div()
                        .mt_1()
                        .text_size(px(11.))
                        .text_color(t.subtle)
                        .truncate()
                        .child(summary["sourceText"].as_str().unwrap_or("").to_owned()),
                );
            }
            if let Some(comment) = value["comment"].as_str().filter(|s| !s.trim().is_empty()) {
                detail = detail.child(
                    div()
                        .mt_2()
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(t.subtle)
                                .child("Comment"),
                        )
                        .child(
                            div()
                                .mt(px(2.))
                                .text_size(px(12.))
                                .line_height(px(20.))
                                .text_color(t.muted)
                                .child(comment.trim().to_owned()),
                        ),
                );
            }
            for change in value["browser"]["style_changes"]
                .as_array()
                .into_iter()
                .flatten()
            {
                detail = detail.child(
                    div()
                        .mt_1()
                        .truncate()
                        .font_family("Menlo")
                        .text_size(px(11.))
                        .text_color(t.muted)
                        .child(format!(
                            "{}: {} → {}",
                            change["property"].as_str().unwrap_or(""),
                            change["from"].as_str().unwrap_or(""),
                            change["to"].as_str().unwrap_or("")
                        )),
                );
            }
            let mut row = div()
                .flex()
                .items_start()
                .gap_2()
                .py_2()
                .when(index + 1 < values.len(), |d| {
                    d.border_b_1().border_color(t.border)
                })
                .child(
                    div()
                        .w(px(24.))
                        .flex_shrink_0()
                        .pt(px(2.))
                        .text_right()
                        .text_size(px(12.))
                        .text_color(t.subtle)
                        .child(format!("{}.", index + 1)),
                )
                .child(detail);
            if removable {
                row = row.child(
                    self.button(format!("remove-annotation-{id}"), "")
                        .size(px(24.))
                        .child(icon("x.svg", 14.))
                        .on_click(
                            cx.listener(move |s, _, _, cx| s.remove_browser_annotation(&id, cx)),
                        ),
                );
            }
            list = list.child(row);
        }
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("annotation-popover")
                    .occlude()
                    .absolute()
                    .left(px(if self.sidebar { 260. } else { 24. }))
                    .bottom(px(l.composer.resting_height
                        + l.composer.footer_gap
                        + l.control.height
                        + 20.))
                    .w(px(420.))
                    .max_w(relative(0.9))
                    .p_3()
                    .rounded_lg()
                    .bg(t.bg)
                    .border_1()
                    .border_color(t.border)
                    .shadow_lg()
                    .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                        s.browser_panel.annotation.list = None;
                        cx.notify()
                    }))
                    .child(list),
            )
            .into_any_element()
    }
    pub(in crate::app) fn render_browser_annotation_editor(
        &self,
        cx: &Context<Self>,
    ) -> AnyElement {
        let state = &self.browser_panel.annotation;
        let t = self.theme;
        if let Some((_, values, removable)) = &state.list {
            return self.annotation_popover(values, *removable, cx);
        }
        let Some(editor) = &state.editor else {
            return div().into_any_element();
        };
        let position = model::editor_position(
            &json!({"left":f32::from(editor.rect.left()),"right":f32::from(editor.rect.right()),"top":f32::from(editor.rect.top()),"bottom":f32::from(editor.rect.bottom())}),
            self.viewport_width as f64,
            self.viewport_height as f64,
            if editor.details { 380. } else { 320. },
        );
        let width = n(&position["bubbleWidth"]);
        let x = n(&position["bubbleLeft"]);
        let y = n(&position["bubbleTop"]);
        let expanded = !editor.comment.read(cx).text().trim().is_empty() || editor.details;
        let mut body = div()
            .id("browser-annotation-editor")
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(width))
            .max_h(px((self.viewport_height - y - 12.).max(76.)))
            .overflow_y_scroll()
            .p_3()
            .rounded(px(16.))
            .bg(t.bg)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                s.browser_panel.annotation.editor = None;
                cx.notify()
            }))
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    s.cancel_annotation_editor(w, cx);
                    cx.stop_propagation();
                } else if e.keystroke.key == "enter"
                    && (e.keystroke.modifiers.platform || e.keystroke.modifiers.control)
                {
                    s.save_browser_annotation(w, cx);
                    cx.stop_propagation();
                }
            }));
        let mut top = div()
            .flex()
            .items_center()
            .child(div().flex_1().min_w_0().child(editor.comment.clone()));
        if !editor.styles.is_empty() {
            top = top.child(
                self.button("annotation-style-controls", "")
                    .child(icon("settings.svg", 18.))
                    .size(px(36.))
                    .on_click(cx.listener(|s, _, _, cx| {
                        if let Some(e) = &mut s.browser_panel.annotation.editor {
                            e.details = !e.details;
                        }
                        cx.notify()
                    })),
            );
        }
        body = body.child(top);
        if editor.details {
            let mut fields = div()
                .id("annotation-style-fields")
                .max_h(px(240.))
                .overflow_y_scroll()
                .mt_3()
                .border_t_1()
                .border_color(t.border)
                .pt_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .mb_2()
                        .child(
                            div()
                                .flex_1()
                                .font_family("Menlo")
                                .text_size(px(12.))
                                .child(
                                    self.prompt_annotations(&editor.session)
                                        .iter()
                                        .find(|v| v["id"] == editor.id)
                                        .and_then(|v| v["browser"]["tag_name"].as_str())
                                        .unwrap_or("")
                                        .to_owned(),
                                ),
                        )
                        .child(
                            self.button("annotation-reset-style", "")
                                .size(px(28.))
                                .child(icon("refresh.svg", 14.))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    if let Some(editor) = &s.browser_panel.annotation.editor {
                                        if let Some(value) = s
                                            .prompt_annotations(&editor.session)
                                            .iter()
                                            .find(|v| v["id"] == editor.id)
                                        {
                                            for (key, input) in &editor.styles {
                                                input.update(cx, |i, cx| {
                                                    i.set_text(
                                                        value["browser"]["computed_styles"][key]
                                                            .as_str()
                                                            .unwrap_or("")
                                                            .to_owned(),
                                                        cx,
                                                    )
                                                });
                                            }
                                        }
                                    }
                                    cx.notify();
                                })),
                        ),
                );
            for (property, input) in &editor.styles {
                fields = fields.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .mb_2()
                        .child(
                            div()
                                .w(px(94.))
                                .text_size(px(12.))
                                .text_color(t.muted)
                                .child(style_label(property)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(32.))
                                .border_1()
                                .border_color(t.border)
                                .rounded_md()
                                .px_2()
                                .child(input.clone()),
                        ),
                );
            }
            body = body.child(fields);
        }
        if expanded {
            let id = editor.id.clone();
            body = body.child(
                div()
                    .mt_2()
                    .pt(px(10.))
                    .border_t_1()
                    .border_color(t.border)
                    .flex()
                    .items_center()
                    .child(
                        self.button("annotation-delete", "")
                            .child(icon("trash.svg", 16.))
                            .on_click(
                                cx.listener(move |s, _, _, cx| {
                                    s.remove_browser_annotation(&id, cx)
                                }),
                            ),
                    )
                    .child(div().flex_1())
                    .child(
                        self.button("annotation-cancel", "Cancel")
                            .on_click(cx.listener(|s, _, w, cx| s.cancel_annotation_editor(w, cx))),
                    )
                    .child(
                        self.button("annotation-save", "Save")
                            .bg(t.fg)
                            .text_color(t.bg)
                            .rounded_full()
                            .on_click(cx.listener(|s, _, w, cx| s.save_browser_annotation(w, cx))),
                    ),
            );
        }
        body.into_any_element()
    }
}
fn n(v: &Value) -> f32 {
    v.as_f64().unwrap_or(0.) as f32
}
fn rect_box(rect: &Value, color: Hsla) -> Div {
    div()
        .absolute()
        .left(px(n(&rect["x"])))
        .top(px(n(&rect["y"])))
        .w(px(n(&rect["width"])))
        .h(px(n(&rect["height"])))
        .border_2()
        .border_color(color)
        .bg(color.opacity(0.1))
}
fn style_label(key: &str) -> &'static str {
    match key {
        "color" => "Text color",
        "background" => "Background",
        "opacity" => "Opacity",
        "font-family" => "Font",
        "font-size" => "Font size",
        "font-weight" => "Font weight",
        "line-height" => "Line height",
        "border-radius" => "Corner radius",
        _ => "",
    }
}
impl Backchat {
    pub(crate) fn browser_annotation_test_snapshot(&self, cx: &App) -> Value {
        let s = &self.browser_panel.annotation;
        json!({"active":self.active,"picker":s.picker.is_some(),"busy":s.busy,"hover":s.hover,"annotations":self.prompt_annotations(&self.active),"editor":s.editor.as_ref().map(|e|json!({"id":e.id,"comment":e.comment.read(cx).text(),"details":e.details})),"tab":self.browser_tab().map(|t|json!({"id":t.id,"url":t.view.read(cx).url(),"bounds":{"x":f32::from(t.view.read(cx).page_bounds().left()),"y":f32::from(t.view.read(cx).page_bounds().top()),"width":f32::from(t.view.read(cx).page_bounds().size.width),"height":f32::from(t.view.read(cx).page_bounds().size.height)},"findOpen":t.find_open,"findText":t.find.read(cx).text(),"zoom":t.zoom})),"attachments":self.attachments,"menu":self.browser_panel.menu})
    }
}
