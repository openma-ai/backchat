//! AttachmentImage.tsx and ComposerAttachmentStrip, shared by draft/sent images.
use super::*;
use std::{cell::RefCell, sync::Arc};
#[derive(Default)]
pub(super) struct AttachmentUi {
    open: Option<(Value, ImageSource, FocusHandle)>,
    triggers: RefCell<HashMap<String, FocusHandle>>,
}
fn image_source(file: &Value) -> Option<ImageSource> {
    let name = file["name"].as_str().unwrap_or("");
    let extension = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let mime = file["mimeType"].as_str().unwrap_or("").to_ascii_lowercase();
    let explicit_svg = file["kind"] == "image" && mime == "image/svg+xml";
    let raster_mime = matches!(
        mime.as_str(),
        "image/png" | "image/jpeg" | "image/webp" | "image/gif" | "image/avif" | "image/bmp"
    );
    if !raster_mime
        && !matches!(
            extension.as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" | "bmp"
        )
        && !explicit_svg
    {
        return None;
    }
    if let Some(data) = file["data"].as_str() {
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .ok()?;
        let format = if explicit_svg {
            ImageFormat::Svg
        } else {
            match if raster_mime {
                mime.trim_start_matches("image/")
            } else {
                extension.as_str()
            } {
                "png" => ImageFormat::Png,
                "jpeg" | "jpg" => ImageFormat::Jpeg,
                "gif" => ImageFormat::Gif,
                "webp" => ImageFormat::Webp,
                "bmp" => ImageFormat::Bmp,
                _ => return None,
            }
        };
        return Some(ImageSource::Image(Arc::new(Image::from_bytes(
            format, bytes,
        ))));
    }
    file["path"].as_str().map(|p| PathBuf::from(p).into())
}
impl Backchat {
    pub(super) fn close_attachment_viewer(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some((_, _, focus)) = self.attachment_ui.open.take() {
            w.focus(&focus);
            cx.notify();
            true
        } else {
            false
        }
    }
    pub(super) fn render_attachment(
        &self,
        id: String,
        file: Value,
        draft: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let name = file["name"].as_str().unwrap_or("Attachment").to_owned();
        let focus = {
            self.attachment_ui
                .triggers
                .borrow_mut()
                .entry(id.clone())
                .or_insert_with(|| cx.focus_handle())
                .clone()
        };
        if let Some(source) = image_source(&file) {
            let clickfile = file.clone();
            let clicksource = source.clone();
            let clickfocus = focus.clone();
            let keyfile = file;
            let keysource = source.clone();
            let keyfocus = focus.clone();
            return div()
                .id(ElementId::Name(id.into()))
                .track_focus(&focus)
                .w(px(128.))
                .h(px(96.))
                .max_w_full()
                .flex_shrink_0()
                .rounded_lg()
                .border_1()
                .border_color(self.theme.border.opacity(if draft { 0.5 } else { 0.4 }))
                .bg(self.theme.bg.opacity(if draft { 0.5 } else { 0.3 }))
                .overflow_hidden()
                .cursor(CursorStyle::PointingHand)
                .focus(|d| d.border_2())
                .child(img(source).size_full().object_fit(ObjectFit::Contain))
                .on_click(cx.listener(move |s, _, w, cx| {
                    w.focus(&clickfocus);
                    s.attachment_ui.open =
                        Some((clickfile.clone(), clicksource.clone(), clickfocus.clone()));
                    w.focus(&s.focus);
                    cx.notify()
                }))
                .on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        s.attachment_ui.open =
                            Some((keyfile.clone(), keysource.clone(), keyfocus.clone()));
                        w.focus(&s.focus);
                        cx.stop_propagation();
                        cx.notify()
                    }
                }))
                .into_any_element();
        }
        let path = file["path"].as_str().unwrap_or("").to_string();
        let uri = file["uri"].as_str().unwrap_or(&path).to_string();
        self.button(id, name)
            .max_w(px(288.))
            .h_auto()
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(self.theme.border)
            .child(icon("file-text.svg", 16.))
            .on_click(cx.listener(move |s, _, _, cx| s.open_link(&uri, cx)))
            .into_any_element()
    }
    pub(super) fn render_draft_attachments(&self, cx: &Context<Self>) -> Div {
        let mut out = div().flex().flex_wrap().items_center().gap_2().py_2();
        for (index, path) in self.attachments.iter().enumerate() {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let file = json!({"name":name,"path":path,"kind":"file"});
            let preview = if image_source(&file).is_some() {
                self.render_attachment(format!("draft-image-{index}"), file, true, cx)
            } else {
                let extension = name
                    .rsplit_once('.')
                    .map(|(_, ext)| ext.chars().take(4).collect::<String>())
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| "FILE".into())
                    .to_uppercase();
                div()
                    .size(px(44.))
                    .rounded_md()
                    .border_1()
                    .border_color(self.theme.border.opacity(0.5))
                    .bg(self.theme.bg.opacity(0.45))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(2.))
                    .child(icon("file-text.svg", 16.))
                    .child(
                        div()
                            .text_size(px(9.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(extension),
                    )
                    .into_any_element()
            };
            out = out.child(
                div()
                    .relative()
                    .group("attachment")
                    .flex_shrink_0()
                    .child(preview)
                    .child(
                        self.button(format!("remove-attachment-{index}"), "×")
                            .absolute()
                            .top(px(2.))
                            .right(px(2.))
                            .size_5()
                            .p_0()
                            .rounded_md()
                            .bg(self.theme.bg.opacity(0.9))
                            .shadow_sm()
                            .opacity(0.)
                            .group_hover("attachment", |d| d.opacity(1.))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.attachments.remove(index);
                                cx.stop_propagation();
                                cx.notify()
                            })),
                    ),
            );
        }
        out
    }
    pub(super) fn render_attachment_viewer(&self, cx: &Context<Self>) -> AnyElement {
        let Some((file, source, _)) = &self.attachment_ui.open else {
            return div().into_any_element();
        };
        let name = file["name"].as_str().unwrap_or("Image").to_string();
        let width = (self.viewport_width - 48.).min(1100.);
        let content = div()
            .w(px(width))
            .max_h(px(self.viewport_height - 48.))
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .rounded_lg()
            .bg(self.theme.panel)
            .border_1()
            .border_color(self.theme.border)
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(name),
                    )
                    .child(
                        self.button("attachment-viewer-close", "×")
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.close_attachment_viewer(w, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("attachment-viewer-scroll")
                    .max_h(px(self.viewport_height * 0.8))
                    .overflow_y_scroll()
                    .rounded_lg()
                    .bg(self.theme.bg.opacity(0.4))
                    .flex()
                    .justify_center()
                    .child(
                        img(source.clone())
                            .max_h(px(self.viewport_height * 0.76))
                            .max_w_full()
                            .object_fit(ObjectFit::Contain),
                    ),
            );
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000080))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| {
                    s.close_attachment_viewer(w, cx);
                }),
            )
            .child(content)
            .into_any_element()
    }
}

impl Backchat {
    pub(crate) fn attachment_test_snapshot(&self, w: &Window, cx: &App) -> Value {
        json!({"open":self.attachment_ui.open.as_ref().map(|(v,_,_)|&v["name"]),"drafts":self.attachments.iter().map(|p|p.display().to_string()).collect::<Vec<_>>(),"focusedTriggers":self.attachment_ui.triggers.borrow().iter().filter(|(_,f)|f.is_focused(w)).map(|(id,_)|id).collect::<Vec<_>>()})
    }
}
