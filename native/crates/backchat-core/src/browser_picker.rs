//! Original browser-element-picker.ts service on Chromium's real CDP connection.
//! DOM extraction/temporary capture marks are bundled original page scripts;
//! lifecycle, requests, geometry and error handling are native Rust.
use crate::browser::BrowserService;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;
const EXTRACT: &str = include_str!("../assets/browser-picker/EXTRACT_ELEMENT_FUNCTION.js");
const MARK: &str = include_str!("../assets/browser-picker/DRAW_CAPTURE_MARKER_FUNCTION.js");
const CLEAR: &str = include_str!("../assets/browser-picker/CLEAR_CAPTURE_MARKER_FUNCTION.js");
const REGION: &str = include_str!("../assets/browser-picker/region.js");
const CLEAR_REGION: &str =
    include_str!("../assets/browser-picker/CLEAR_REGION_CAPTURE_EXPRESSION.js");
#[derive(Default)]
struct State {
    active: bool,
    closing: bool,
    hover: Value,
    layout: Value,
}
pub struct BrowserPicker {
    service: BrowserService,
    tab: String,
    state: Mutex<State>,
    version: AtomicU64,
}
impl BrowserPicker {
    pub fn new(service: BrowserService, tab: String) -> Self {
        Self {
            service,
            tab,
            state: Mutex::default(),
            version: AtomicU64::new(0),
        }
    }
    fn cdp(&self, method: &str, params: Value) -> Result<Value> {
        self.service
            .cdp(&self.tab, method, params, Duration::from_secs(15))
            .with_context(|| method.to_owned())
    }
    fn active(&self) -> Result<()> {
        let state = self.state.lock().unwrap();
        anyhow::ensure!(
            state.active && !state.closing,
            "Browser element picker is not active"
        );
        Ok(())
    }
    pub fn begin(&self) -> Result<()> {
        self.cancel();
        let tab = self
            .service
            .tabs()
            .into_iter()
            .find(|v| v["id"] == self.tab)
            .context("Browser view is unavailable")?;
        anyhow::ensure!(tab["loading"] != true, "Browser page is still loading");
        anyhow::ensure!(
            tab["devToolsOpen"] != true,
            "Browser debugger is already attached"
        );
        self.state.lock().unwrap().active = true;
        for method in ["DOM.enable", "Page.enable", "Runtime.enable"] {
            if let Err(e) = self.cdp(method, json!({})) {
                self.cancel();
                return Err(e);
            }
        }
        Ok(())
    }
    pub fn cancel(&self) {
        self.version.fetch_add(1, Ordering::SeqCst);
        *self.state.lock().unwrap() = State::default();
    }
    pub fn hover(&self, x: f64, y: f64) -> Result<Value> {
        self.active()?;
        anyhow::ensure!(
            x.is_finite() && y.is_finite(),
            "Browser pointer coordinates are invalid"
        );
        let version = self.version.fetch_add(1, Ordering::SeqCst) + 1;
        let layout = self.cdp("Page.getLayoutMetrics", json!({}))?["cssLayoutViewport"].clone();
        let width = number(&layout["clientWidth"]);
        let height = number(&layout["clientHeight"]);
        anyhow::ensure!(
            width > 0. && height > 0.,
            "Browser page viewport is not ready"
        );
        let x = js_round(x.clamp(0., width - 1.));
        let y = js_round(y.clamp(0., height - 1.));
        let location=self.cdp("DOM.getNodeForLocation",json!({"x":x,"y":y,"includeUserAgentShadowDOM":true,"ignorePointerEventsNone":true})).unwrap_or(Value::Null);
        let described = if number(&location["backendNodeId"]) > 0. {
            self.cdp(
                "DOM.describeNode",
                json!({"backendNodeId":location["backendNodeId"]}),
            )?
        } else {
            let evaluated=self.cdp("Runtime.evaluate",json!({"expression":format!("document.elementFromPoint({x}, {y})"),"objectGroup":"backchat-browser-annotation-hit-test","returnByValue":false,"silent":true}))?;
            let Some(object) = evaluated["result"]["objectId"]
                .as_str()
                .filter(|s| !s.is_empty())
            else {
                return Ok(Value::Null);
            };
            let result = self.cdp("DOM.describeNode", json!({"objectId":object}));
            let _ = self.cdp("Runtime.releaseObject", json!({"objectId":object}));
            result?
        };
        let node = &described["node"];
        let backend = &node["backendNodeId"];
        if number(backend) <= 0. {
            return Ok(Value::Null);
        }
        let model = self.cdp("DOM.getBoxModel", json!({"backendNodeId":backend}))?;
        let rect = rect_from_border(&model["model"]["border"], &layout);
        if rect.is_null() {
            return Ok(Value::Null);
        }
        let tag = node["localName"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or(node["nodeName"].as_str())
            .unwrap_or("element")
            .to_lowercase();
        let mut attrs = json!({});
        for pair in node["attributes"]
            .as_array()
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .chunks(2)
        {
            if pair.len() == 2 {
                if let (Some(k), Some(v)) = (pair[0].as_str(), pair[1].as_str()) {
                    attrs[k] = json!(v);
                }
            }
        }
        let selector = hover_selector(&tag, &attrs);
        let frame = node["frameId"]
            .as_str()
            .or(location["frameId"].as_str())
            .unwrap_or("");
        let hover = json!({"backendNodeId":backend,"frameId":frame,"selector":selector,"tag_name":tag,"rect":rect,"label":format!("{selector}  {}x{}",js_round(number(&rect["width"])),js_round(number(&rect["height"])))});
        let mut state = self.state.lock().unwrap();
        if self.version.load(Ordering::SeqCst) != version || state.closing || !state.active {
            return Ok(Value::Null);
        }
        state.hover = hover.clone();
        state.layout = layout;
        let mut public = hover;
        public.as_object_mut().unwrap().remove("backendNodeId");
        public.as_object_mut().unwrap().remove("frameId");
        Ok(public)
    }
    pub fn commit(&self) -> Result<Value> {
        self.active()?;
        let (hover, layout) = {
            let mut state = self.state.lock().unwrap();
            if state.hover.is_null() {
                return Ok(Value::Null);
            }
            state.closing = true;
            (state.hover.clone(), state.layout.clone())
        };
        let mut object = None;
        let mut marked = false;
        let result = (|| {
            let mut params = json!({"backendNodeId":hover["backendNodeId"]});
            if let Some(frame) = hover["frameId"].as_str().filter(|s| !s.is_empty()) {
                if let Ok(world)=self.cdp("Page.createIsolatedWorld",json!({"frameId":frame,"worldName":"backchat-browser-annotation","grantUniveralAccess":false})){if number(&world["executionContextId"])!=0.{params["executionContextId"]=world["executionContextId"].clone();}}
            }
            let resolved = self.cdp("DOM.resolveNode", params)?;
            let id = resolved["object"]["objectId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("Selected browser element is no longer available")?
                .to_owned();
            object = Some(id.clone());
            let extraction = self.cdp(
                "Runtime.callFunctionOn",
                json!({"objectId":id,"functionDeclaration":EXTRACT,"returnByValue":true}),
            )?;
            let mut element = extraction["result"]["value"].clone();
            anyhow::ensure!(
                element["selector"].as_str().is_some_and(|s| !s.is_empty())
                    && element["tag_name"].as_str().is_some_and(|s| !s.is_empty()),
                "Selected browser element could not be serialized"
            );
            element["rect"] = hover["rect"].clone();
            element["viewport"] = json!({"width":number(&layout["clientWidth"]),"height":number(&layout["clientHeight"]),"device_pixel_ratio":element["viewport"]["device_pixel_ratio"].as_f64().unwrap_or(1.)});
            self.cdp("Runtime.callFunctionOn",json!({"objectId":id,"functionDeclaration":MARK,"arguments":[{"value":hover["label"]}],"returnByValue":true,"awaitPromise":true}))?;
            marked = true;
            let capture = self.cdp(
                "Page.captureScreenshot",
                json!({"format":"png","fromSurface":true,"captureBeyondViewport":false}),
            )?;
            let data = capture["data"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("Browser page screenshot was empty")?;
            Ok(json!({"element":element,"screenshotData":data}))
        })();
        if let Some(id) = object {
            if marked {
                let _ = self.cdp(
                    "Runtime.callFunctionOn",
                    json!({"objectId":id,"functionDeclaration":CLEAR,"returnByValue":true}),
                );
            }
            let _ = self.cdp("Runtime.releaseObject", json!({"objectId":id}));
        }
        self.cancel();
        result
    }
    pub fn capture_region(&self, input: &Value) -> Result<Value> {
        self.active()?;
        self.state.lock().unwrap().closing = true;
        self.version.fetch_add(1, Ordering::SeqCst);
        let mut marked = false;
        let result = (|| {
            let layout = self.cdp("Page.getLayoutMetrics", json!({}))?["cssLayoutViewport"].clone();
            let viewport = json!({"width":number(&layout["clientWidth"]),"height":number(&layout["clientHeight"])});
            let rect = normalize_region(input, &viewport);
            anyhow::ensure!(
                number(&rect["width"]) >= 6. && number(&rect["height"]) >= 6.,
                "Selected browser region is too small"
            );
            let marker=self.cdp("Runtime.evaluate",json!({"expression":REGION.replace("__BACKCHAT_RECT__",&rect.to_string()),"returnByValue":true,"awaitPromise":true}))?;
            marked = true;
            let capture = self.cdp(
                "Page.captureScreenshot",
                json!({"format":"png","fromSurface":true,"captureBeyondViewport":false}),
            )?;
            let data = capture["data"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("Browser page screenshot was empty")?;
            let tab = self
                .service
                .tabs()
                .into_iter()
                .find(|v| v["id"] == self.tab)
                .context("Browser view is unavailable")?;
            Ok(
                json!({"screenshotData":data,"region":{"url":tab["url"],"title":tab["title"],"rect":rect,"viewport":{"width":viewport["width"],"height":viewport["height"],"device_pixel_ratio":marker["result"]["value"]["devicePixelRatio"].as_f64().unwrap_or(1.)}}}),
            )
        })();
        if marked {
            let _ = self.cdp(
                "Runtime.evaluate",
                json!({"expression":CLEAR_REGION,"returnByValue":true}),
            );
        }
        self.cancel();
        result
    }
}
fn number(v: &Value) -> f64 {
    v.as_f64().filter(|n| n.is_finite()).unwrap_or(0.)
}
fn js_round(v: f64) -> f64 {
    (v + 0.5).floor()
}
fn rounded(v: f64) -> f64 {
    js_round(v * 100.) / 100.
}
fn css_escape(text: &str) -> String {
    let chars: Vec<_> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    if chars.first().is_some_and(char::is_ascii_digit) {
        out.push('\\');
        out.push(chars[0]);
        i = 1
    } else if chars.first() == Some(&'-') && chars.get(1).is_some_and(char::is_ascii_digit) {
        out.push_str("\\-");
        out.push(chars[1]);
        i = 2
    }
    for c in &chars[i..] {
        if !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-') {
            out.push('\\')
        }
        out.push(*c)
    }
    out
}
pub fn hover_selector(tag: &str, attributes: &Value) -> String {
    if let Some(id) = attributes["id"].as_str().filter(|s| !s.is_empty()) {
        return format!("#{}", css_escape(id));
    }
    if let Some(id) = attributes["data-testid"].as_str().filter(|s| !s.is_empty()) {
        return format!("[data-testid=\"{}\"]", css_escape(id));
    }
    format!(
        "{}{}",
        if tag.is_empty() { "element" } else { tag },
        attributes["class"]
            .as_str()
            .unwrap_or("")
            .split_whitespace()
            .take(2)
            .map(|s| format!(".{}", css_escape(s)))
            .collect::<String>()
    )
}
pub fn rect_from_border(border: &Value, layout: &Value) -> Value {
    let Some(b) = border.as_array().filter(|v| v.len() >= 8) else {
        return Value::Null;
    };
    let xs = [0, 2, 4, 6].map(|i| number(&b[i]));
    let ys = [1, 3, 5, 7].map(|i| number(&b[i]));
    let left = xs.into_iter().fold(f64::INFINITY, f64::min);
    let right = xs.into_iter().fold(f64::NEG_INFINITY, f64::max);
    let top = ys.into_iter().fold(f64::INFINITY, f64::min);
    let bottom = ys.into_iter().fold(f64::NEG_INFINITY, f64::max);
    coordinates(
        json!({"x":rounded(left-number(&layout["pageX"])),"y":rounded(top-number(&layout["pageY"])),"width":rounded(right-left),"height":rounded(bottom-top)}),
    )
}
pub fn normalize_region(input: &Value, viewport: &Value) -> Value {
    let x = number(&input["x"]);
    let y = number(&input["y"]);
    let width = number(&input["width"]);
    let height = number(&input["height"]);
    let vw = number(&viewport["width"]).max(0.);
    let vh = number(&viewport["height"]).max(0.);
    let left = x.min(x + width).clamp(0., vw);
    let right = x.max(x + width).clamp(0., vw);
    let top = y.min(y + height).clamp(0., vh);
    let bottom = y.max(y + height).clamp(0., vh);
    coordinates(
        json!({"x":rounded(left),"y":rounded(top),"width":rounded((right-left).max(0.)),"height":rounded((bottom-top).max(0.))}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_geometry_cases() {
        let rows: Vec<Value> =
            serde_json::from_str(include_str!("../../../fixtures/browser-picker-oracle.json"))
                .unwrap();
        for (index, row) in rows.iter().enumerate() {
            let args = &row["args"];
            let actual = match row["name"].as_str().unwrap() {
                "hoverSelector" => json!(hover_selector(args[0].as_str().unwrap(), &args[1])),
                "normalizeRegion" => normalize_region(&args[0], &args[1]),
                "rectFromBorderQuad" => rect_from_border(&args[0], &args[1]),
                _ => unreachable!(),
            };
            assert_eq!(actual, row["result"], "picker geometry {index}");
        }
    }
}

fn coordinates(mut value: Value) -> Value {
    for v in value
        .as_object_mut()
        .into_iter()
        .flat_map(|o| o.values_mut())
    {
        if let Some(n) = v
            .as_f64()
            .filter(|n| n.fract() == 0. && *n >= i64::MIN as f64 && *n < i64::MAX as f64)
        {
            *v = json!(n as i64)
        }
    }
    value
}
