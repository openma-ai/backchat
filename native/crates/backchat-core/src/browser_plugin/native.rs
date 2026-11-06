//! Browser DOM operations use the original page-platform scripts. Rust owns routing,
//! waits, identities, policy, event lifetimes, screenshots, and result semantics.
use crate::browser::BrowserService;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
const TIMEOUT: Duration = Duration::from_secs(30);
fn evaluate(
    service: &BrowserService,
    id: &str,
    expression: String,
    context: Option<i64>,
) -> Result<Value> {
    let mut params = json!({"expression":expression,"returnByValue":true,"awaitPromise":true,"userGesture":true});
    if let Some(context) = context {
        params["contextId"] = json!(context);
    }
    let value = service.cdp(id, "Runtime.evaluate", params, TIMEOUT)?;
    if let Some(error) = value.get("exceptionDetails") {
        let description = error["exception"]["description"]
            .as_str()
            .or(error["text"].as_str())
            .unwrap_or("JavaScript evaluation failed");
        bail!(
            "{}",
            description
                .lines()
                .next()
                .unwrap_or(description)
                .strip_prefix("Error: ")
                .unwrap_or(description.lines().next().unwrap_or(description))
        );
    }
    Ok(value["result"]["value"].clone())
}
fn script(source: &str, values: &[(&str, Value)]) -> String {
    let mut out = source.to_owned();
    for (key, value) in values {
        out = out.replace(&json!(key).to_string(), &value.to_string());
    }
    out
}
fn tab_info(service: &BrowserService, id: &str) -> Result<Value> {
    let row = service
        .tabs()
        .into_iter()
        .find(|r| r["id"] == id)
        .with_context(|| format!("tabs.get could not find tab id \"{id}\""))?;
    let mut out = json!({"id":id});
    for key in ["title", "url"] {
        if row[key].as_str().is_some_and(|s| !s.is_empty()) {
            out[key] = row[key].clone();
        }
    }
    Ok(out)
}
pub fn native_operation(
    service: &BrowserService,
    id: &str,
    method: &str,
    p: &Value,
) -> Result<Value> {
    match method {
        "get" => tab_info(service, id),
        "goto" => {
            let url = p["url"].as_str().context("Missing URL")?;
            service.send(json!({"op":"navigate","tab":id,"url":url}))?;
            let expected = url::Url::parse(url)?.to_string();
            let deadline = Instant::now() + TIMEOUT;
            loop {
                let row = service
                    .tabs()
                    .into_iter()
                    .find(|r| r["id"] == id)
                    .context("Browser tab closed during navigation")?;
                if row["url"]
                    .as_str()
                    .and_then(|s| url::Url::parse(s).ok())
                    .is_some_and(|u| u.to_string() == expected)
                    && row["loading"] != true
                {
                    return tab_info(service, id);
                }
                ensure!(Instant::now() < deadline, "Browser navigation timed out");
                std::thread::sleep(Duration::from_millis(15));
            }
        }
        "reload" | "back" | "forward" => {
            service.send(json!({"op":method,"tab":id}))?;
            tab_info(service, id)
        }
        "evaluate" => evaluate(service, id, format!("(0,eval)({})", p["expression"]), None),
        "domSnapshot" => evaluate(
            service,
            id,
            include_str!("../../assets/browser/DOM_SNAPSHOT_SCRIPT.js").into(),
            None,
        ),
        "domCuaSnapshot" => evaluate(
            service,
            id,
            include_str!("../../assets/browser/DOM_CUA_SNAPSHOT_SCRIPT.js").into(),
            None,
        ),
        "pageAssets" => evaluate(
            service,
            id,
            include_str!("../../assets/browser/PAGE_ASSETS_SCRIPT.js").into(),
            None,
        ),
        "click" | "type" => {
            let action = if method == "click" {
                "element.scrollIntoView({block:'center',inline:'center'});element.click();".into()
            } else {
                format!(
                    "element.focus();const text={};if('value' in element){{element.value=text;element.dispatchEvent(new Event('input',{{bubbles:true}}));element.dispatchEvent(new Event('change',{{bubbles:true}}));}}else{{element.textContent=text;element.dispatchEvent(new InputEvent('input',{{bubbles:true,inputType:'insertText',data:text}}));}}",
                    p["text"]
                )
            };
            evaluate(
                service,
                id,
                format!(
                    "(()=>{{const selector={};const element=document.querySelector(selector);if(!element)throw new Error('No element matches selector: '+selector);{action}return null;}})()",
                    p["selector"]
                ),
                None,
            )
        }
        "press" => {
            let key = p["key"].as_str().unwrap_or("");
            for kind in ["keyDown", "keyUp"] {
                service.cdp(
                    id,
                    "Input.dispatchKeyEvent",
                    json!({"type":kind,"key":key,"code":key,"windowsVirtualKeyCode":key_code(key)}),
                    TIMEOUT,
                )?;
            }
            Ok(Value::Null)
        }
        "cuaClick" => {
            let expression = script(
                include_str!("../../assets/browser/coordinateClickScript.js"),
                &[("__X__", p["x"].clone()), ("__Y__", p["y"].clone())],
            );
            let result = evaluate(service, id, expression, None)?;
            ensure!(
                result["ok"] == true,
                "{}",
                result["error"]
                    .as_str()
                    .unwrap_or("coordinate click script failed")
            );
            Ok(Value::Null)
        }
        "domCuaClick" => evaluate(
            service,
            id,
            format!(
                "(()=>{{const node_id={};{} const element=domCuaElementByNodeId(node_id);element.scrollIntoView({{block:'center',inline:'center'}});element.click();return null;}})()",
                p["nodeId"],
                include_str!("../../assets/browser/DOM_CUA_RUNTIME_SCRIPT.js")
            ),
            None,
        ),
        "locatorCount"
        | "locatorClick"
        | "locatorFill"
        | "locatorPress"
        | "locatorSetChecked"
        | "locatorSelectOption"
        | "locatorInnerText"
        | "locatorAttribute" => {
            let operation = match method {
                "locatorCount" => "count",
                "locatorClick" => "click",
                "locatorFill" => "fill",
                "locatorPress" => "press",
                "locatorSetChecked" => "setChecked",
                "locatorSelectOption" => "selectOption",
                "locatorInnerText" => "innerText",
                _ => "attribute",
            };
            let args = match method {
                "locatorFill" => json!([p["text"]]),
                "locatorPress" => json!([p["key"]]),
                "locatorSetChecked" => json!([p["checked"]]),
                "locatorSelectOption" => json!([p["value"]]),
                "locatorAttribute" => json!([p["name"]]),
                _ => json!([]),
            };
            let locator = &p["locator"];
            if method == "locatorClick" && locator["kind"] != "frame" {
                let point = evaluate(
                    service,
                    id,
                    script(
                        include_str!("../../assets/browser/locatorClickPointScript.js"),
                        &[("__LOCATOR__", locator.clone())],
                    ),
                    None,
                )?;
                let (x, y) = (
                    point["x"]
                        .as_f64()
                        .context("Locator click did not return finite viewport coordinates")?,
                    point["y"]
                        .as_f64()
                        .context("Locator click did not return finite viewport coordinates")?,
                );
                for (kind, button, clicks) in [
                    ("mouseMoved", "none", 0),
                    ("mousePressed", "left", 1),
                    ("mouseReleased", "left", 1),
                ] {
                    service.cdp(id,"Input.dispatchMouseEvent",json!({"type":kind,"x":x.round(),"y":y.round(),"button":button,"clickCount":clicks}),TIMEOUT)?;
                }
                std::thread::sleep(Duration::from_millis(100));
                return Ok(Value::Null);
            }
            let expression = script(
                include_str!("../../assets/browser/locatorOperationScript.js"),
                &[
                    ("__LOCATOR__", locator.clone()),
                    ("__OPERATION__", json!(operation)),
                    ("__ARGS__", args.clone()),
                ],
            );
            match evaluate(service, id, expression, None) {
                Err(e)
                    if locator["kind"] == "frame"
                        && e.to_string()
                            .contains("Frame locator target is not accessible") =>
                {
                    frame_locator(service, id, locator, operation, &args)
                }
                other => other,
            }
        }
        "screenshot" => {
            let options = &p["options"];
            let mut params = json!({"format":"jpeg","quality":85,"captureBeyondViewport":false});
            if options["clip"].is_object() {
                let mut clip = options["clip"].clone();
                clip["scale"] = json!(1);
                params["clip"] = clip;
            } else if options["fullPage"] == true {
                let metrics = service.cdp(id, "Page.getLayoutMetrics", json!({}), TIMEOUT)?;
                let content = metrics
                    .get("cssContentSize")
                    .unwrap_or(&metrics["contentSize"]);
                params["captureBeyondViewport"] = json!(true);
                params["clip"] = json!({"x":0,"y":0,"width":content["width"],"height":content["height"],"scale":1});
            }
            let result = service.cdp(id, "Page.captureScreenshot", params, TIMEOUT)?;
            Ok(json!({"mimeType":"image/jpeg","base64":result["data"]}))
        }
        "acceptDialog" | "dismissDialog" => {
            let mut params = json!({"accept":method=="acceptDialog"});
            if let Some(text) = p.get("promptText") {
                params["promptText"] = text.clone();
            }
            service.cdp(id, "Page.handleJavaScriptDialog", params, TIMEOUT)?;
            Ok(Value::Null)
        }
        _ => bail!("Unknown native browser operation {method}"),
    }
}
fn key_code(key: &str) -> u32 {
    match key {
        "Enter" => 13,
        "Tab" => 9,
        "Escape" => 27,
        "Backspace" => 8,
        "Delete" => 46,
        "ArrowLeft" => 37,
        "ArrowUp" => 38,
        "ArrowRight" => 39,
        "ArrowDown" => 40,
        _ => key
            .chars()
            .next()
            .filter(|_| key.chars().count() == 1)
            .map(|c| c.to_ascii_uppercase() as u32)
            .unwrap_or(0),
    }
}
fn frame_locator(
    service: &BrowserService,
    id: &str,
    locator: &Value,
    operation: &str,
    args: &Value,
) -> Result<Value> {
    let tree = service.cdp(id, "Page.getFrameTree", json!({}), TIMEOUT)?;
    let mut node = tree["frameTree"].clone();
    let mut context = None;
    let mut locator = locator.clone();
    while locator["kind"] == "frame" {
        let expression = script(
            include_str!("../../assets/browser/frameIndexScript.js"),
            &[("__LOCATOR__", locator["frame"].clone())],
        );
        let index = evaluate(service, id, expression, context)?
            .as_u64()
            .context("Frame locator returned invalid frame index")? as usize;
        node = node["childFrames"]
            .as_array()
            .and_then(|a| a.get(index))
            .cloned()
            .context("Frame locator target is not accessible")?;
        let world = service.cdp(
            id,
            "Page.createIsolatedWorld",
            json!({"frameId":node["frame"]["id"],"worldName":"backchat-browser-locator"}),
            TIMEOUT,
        )?;
        context = world["executionContextId"].as_i64();
        locator = locator["locator"].clone();
    }
    evaluate(
        service,
        id,
        script(
            include_str!("../../assets/browser/locatorOperationScript.js"),
            &[
                ("__LOCATOR__", locator),
                ("__OPERATION__", json!(operation)),
                ("__ARGS__", args.clone()),
            ],
        ),
        context,
    )
}
