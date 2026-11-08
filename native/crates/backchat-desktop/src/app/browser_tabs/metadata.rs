//! Page-context favicon fetching and the original data-URL-only native icon view.
use super::*;
use backchat_core::browser_metadata;
use std::sync::Arc;
pub(super) fn navigation_label(url: &str) -> String {
    if url == "about:blank" {
        return "New tab".into();
    }
    url::Url::parse(url)
        .map(|v| v.host_str().unwrap_or("").to_owned())
        .unwrap_or_else(|_| "Browser".into())
}
fn decode_data_url(raw: &str) -> Option<(String, Vec<u8>)> {
    if !browser_metadata::image_data_url(raw) {
        return None;
    }
    let (header, data) = raw.split_once(',')?;
    let mime = header[5..].split(';').next()?.to_ascii_lowercase();
    let mut bytes = vec![];
    let mut at = 0;
    let data = data.as_bytes();
    while at < data.len() {
        if data[at] == b'%' && at + 2 < data.len() {
            let hex = std::str::from_utf8(&data[at + 1..at + 3]).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            bytes.push(data[at]);
            at += 1;
        }
    }
    if header.split(';').any(|s| s.eq_ignore_ascii_case("base64")) {
        use base64::Engine;
        bytes.retain(|b| !b.is_ascii_whitespace());
        bytes = base64::engine::general_purpose::STANDARD
            .decode(bytes)
            .ok()?;
    }
    Some((mime, bytes))
}
fn image_source(raw: &str) -> Option<ImageSource> {
    let (mime, mut bytes) = decode_data_url(raw)?;
    let format = if mime == "image/svg+xml" {
        ImageFormat::Svg
    } else if let Some(format) = ImageFormat::from_mime_type(&mime) {
        format
    } else {
        // Chromium commonly reports favicon ICO data as image/x-icon. GPUI has no
        // encoded ICO enum, so decode its real pixels and hand its PNG to GPUI.
        let image = image::load_from_memory(&bytes).ok()?;
        let mut out = std::io::Cursor::new(vec![]);
        image.write_to(&mut out, image::ImageFormat::Png).ok()?;
        bytes = out.into_inner();
        ImageFormat::Png
    };
    Some(ImageSource::Image(Arc::new(Image::from_bytes(
        format, bytes,
    ))))
}
impl Backchat {
    pub(super) fn load_browser_favicon(
        &mut self,
        id: &str,
        url: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self
            .browser_panel
            .buckets
            .values()
            .flat_map(|b| &b.tabs)
            .find(|t| t.id == id)
            .map(|t| t.view.clone())
        else {
            return;
        };
        if let Ok(request)=view.update(cx,|v,_|v.cdp("Runtime.evaluate",json!({"expression":browser_metadata::favicon_script(url),"awaitPromise":true,"returnByValue":true}))) {self.browser_panel.pending.insert((id.into(),request),"favicon".into());}
    }
    pub(super) fn publish_browser_favicon(&mut self, id: &str, url: &str, cx: &mut Context<Self>) {
        if !browser_metadata::image_data_url(url) {
            return;
        }
        let page = self
            .browser_panel
            .buckets
            .values()
            .flat_map(|b| &b.tabs)
            .find(|t| t.id == id)
            .map(|t| t.view.read(cx).url().to_owned());
        if let Some(page) = page {
            if let Some(row) = self
                .browser_panel
                .history
                .iter_mut()
                .find(|row| visit_key(row["url"].as_str().unwrap_or("")) == visit_key(&page))
            {
                if browser_metadata::update_history(row, None, Some(url)) {
                    self.save_browser_history();
                }
            }
        }
        self.patch_browser_side_metadata(id, json!({"faviconUrl":url}), cx);
    }
    pub(in crate::app) fn browser_favicon(
        &self,
        url: Option<&str>,
        size: f32,
        active: bool,
    ) -> AnyElement {
        let color = if active {
            self.theme.fg
        } else {
            self.theme.subtle
        };
        let fallback = move || icon("globe.svg", size).text_color(color).into_any_element();
        let Some(url) = url.filter(|s| browser_metadata::image_data_url(s)) else {
            return fallback();
        };
        let source = {
            let mut cache = self.browser_panel.favicon_images.borrow_mut();
            if !cache.contains_key(url) {
                if cache.len() >= 128 {
                    cache.clear();
                }
                cache.insert(url.into(), image_source(url));
            }
            cache.get(url).and_then(Clone::clone)
        };
        match source {
            Some(source) => img(source)
                .size(px(size))
                .flex_shrink_0()
                .rounded(px(2.))
                .object_fit(ObjectFit::Contain)
                .with_fallback(fallback)
                .into_any_element(),
            None => fallback(),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn only_inline_image_favicons_are_rendered() {
        assert!(image_source("https://example.test/a.png").is_none());
        assert!(image_source("data:text/plain;base64,aGk=").is_none());
        assert!(image_source("data:image/png;base64,invalid!").is_none());
        assert_eq!(
            decode_data_url("data:image/svg+xml,%3Csvg%20x%3D%22a+b%22/%3E")
                .unwrap()
                .1,
            b"<svg x=\"a+b\"/>"
        );
        assert_eq!(navigation_label("about:blank"), "New tab");
        assert_eq!(
            navigation_label("https://example.test:8080/a"),
            "example.test"
        );
    }
}
