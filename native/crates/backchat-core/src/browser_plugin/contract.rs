//! The original MCP boundary: normalization is distinct from backend operations.
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
#[derive(Debug)]
pub struct Call {
    pub method: &'static str,
    pub args: Vec<Value>,
}
pub fn tools() -> Vec<Value> {
    serde_json::from_str(include_str!(
        "../../../../fixtures/browser-plugin-tools.json"
    ))
    .unwrap()
}
pub fn decode(name: &str, input: &Value) -> Result<Call> {
    let method = match name.strip_prefix("browser.").unwrap_or("") {
        "list" => "listBrowsers",
        "documentation" => "documentation",
        "get" => "getBrowser",
        "tabs" => "listTabs",
        "selected_tab" => "selectedTab",
        "user_open_tabs" => "userOpenTabs",
        "get_tab" => "getTab",
        "name_session" => "nameSession",
        "session_name" => "getSessionName",
        "select_tab" => "selectTab",
        "new_tab" => "newTab",
        "goto" => "goto",
        "visibility_get" => "getVisibility",
        "visibility_set" => "setVisibility",
        "viewport_set" => "setViewport",
        "viewport_reset" => "resetViewport",
        "reload" => "reload",
        "back" => "back",
        "forward" => "forward",
        "wait_for_url" => "waitForURL",
        "wait_for_load_state" => "waitForLoadState",
        "title" => "title",
        "url" => "url",
        "close_tab" => "closeTab",
        "screenshot" => "screenshot",
        "console_logs" => "devLogs",
        "dom_snapshot" => "domSnapshot",
        "evaluate" => "evaluate",
        "click" => "click",
        "type" => "type",
        "keypress" => "press",
        "cua_click" => "cuaClick",
        "dom_cua_snapshot" => "domCuaSnapshot",
        "dom_cua_click" => "domCuaClick",
        "locator_count" => "locatorCount",
        "locator_click" => "locatorClick",
        "locator_fill" => "locatorFill",
        "locator_press" => "locatorPress",
        "locator_set_checked" => "locatorSetChecked",
        "locator_select_option" => "locatorSelectOption",
        "locator_inner_text" => "locatorInnerText",
        "locator_attribute" => "locatorAttribute",
        "dialog" => "getDialog",
        "dialog_accept" => "acceptDialog",
        "dialog_dismiss" => "dismissDialog",
        "page_assets" => "pageAssets",
        "bundle_assets" => "bundleAssets",
        "clipboard_read_text" => "clipboardReadText",
        "clipboard_write_text" => "clipboardWriteText",
        _ => bail!("unknown Browser MCP tool: {name}"),
    };
    let string = |key: &str| read(input, key, "string", name);
    if matches!(
        method,
        "listBrowsers" | "documentation" | "clipboardReadText"
    ) {
        return Ok(Call {
            method,
            args: vec![],
        });
    }
    if method == "clipboardWriteText" {
        return Ok(Call {
            method,
            args: vec![string("text")?],
        });
    }
    let browser = string("browser")?;
    if matches!(
        method,
        "getBrowser"
            | "listTabs"
            | "selectedTab"
            | "userOpenTabs"
            | "getSessionName"
            | "newTab"
            | "getVisibility"
            | "resetViewport"
    ) {
        return Ok(Call {
            method,
            args: vec![browser],
        });
    }
    if method == "setVisibility" {
        return Ok(Call {
            method,
            args: vec![browser, read(input, "visible", "boolean", name)?],
        });
    }
    if method == "setViewport" {
        return Ok(Call {
            method,
            args: vec![
                browser,
                json!({"width":read(input,"width","number",name)?,"height":read(input,"height","number",name)?}),
            ],
        });
    }
    let mut params = json!({"browser":browser});
    if method == "nameSession" {
        params["name"] = string("name")?;
        return Ok(Call {
            method,
            args: vec![params],
        });
    }
    params["tabId"] = string("tabId")?;
    if method.starts_with("locator") {
        params["locator"] = locator(&input["locator"], name)?;
    }
    for key in match method {
        "goto" | "waitForURL" => vec!["url"],
        "evaluate" => vec!["expression"],
        "click" => vec!["selector"],
        "type" => vec!["selector", "text"],
        "press" | "locatorPress" => vec!["key"],
        "domCuaClick" => vec!["nodeId"],
        "locatorFill" => vec!["text"],
        "locatorAttribute" => vec!["name"],
        _ => vec![],
    } {
        params[key] = string(key)?;
    }
    if method == "cuaClick" {
        for key in ["x", "y"] {
            params[key] = read(input, key, "number", name)?;
        }
    }
    if method == "locatorSetChecked" {
        params["checked"] = read(input, "checked", "boolean", name)?;
    }
    if method == "locatorSelectOption" {
        let value = &input["value"];
        ensure!(
            value.as_str().is_some_and(|s| !s.is_empty())
                || value.as_array().is_some_and(|a| !a.is_empty()
                    && a.iter().all(|v| v.as_str().is_some_and(|s| !s.is_empty()))),
            "{name} requires value"
        );
        params["value"] = value.clone();
    }
    if method == "acceptDialog" && input["promptText"].is_string() {
        params["promptText"] = input["promptText"].clone();
    }
    if matches!(method, "waitForURL" | "waitForLoadState") {
        let key = if method == "waitForURL" {
            "waitUntil"
        } else {
            "state"
        };
        // Original reads timeout/poll before state for URL, but state first for load-state.
        if method == "waitForURL" {
            for key in ["timeoutMs", "pollMs"] {
                if input.get(key).is_some() {
                    params[key] = read(input, key, "number", name)?;
                }
            }
        }
        if let Some(state) = input.get(key) {
            ensure!(
                matches!(
                    state.as_str(),
                    Some("domcontentloaded" | "load" | "networkidle")
                ),
                "{name} requires supported state"
            );
            params[key] = state.clone();
        }
        if method == "waitForLoadState" {
            for key in ["timeoutMs", "pollMs"] {
                if input.get(key).is_some() {
                    params[key] = read(input, key, "number", name)?;
                }
            }
        }
    }
    if method == "screenshot" {
        let mut options = json!({});
        if input["clip"].is_object() {
            let mut clip = json!({});
            for key in ["x", "y", "width", "height"] {
                clip[key] = read(&input["clip"], key, "number", name)?;
            }
            ensure!(
                clip["width"].as_f64().unwrap() > 0. && clip["height"].as_f64().unwrap() > 0.,
                "{name} requires positive clip size"
            );
            options["clip"] = clip;
        }
        if input["fullPage"].is_boolean() {
            options["fullPage"] = input["fullPage"].clone();
        }
        if !options.as_object().unwrap().is_empty() {
            params["options"] = options;
        }
    }
    if method == "devLogs" {
        for key in ["pageUrl", "filter"] {
            if input[key]
                .as_str()
                .is_some_and(|s| key == "pageUrl" || !s.is_empty())
            {
                params[key] = input[key].clone();
            }
        }
        if let Some(levels) = input.get("levels") {
            ensure!(
                levels.as_array().is_some_and(|a| !a.is_empty()
                    && a.iter().all(|v| matches!(
                        v.as_str(),
                        Some("debug" | "info" | "log" | "warn" | "error")
                    ))),
                "{name} requires levels"
            );
            params["levels"] = levels.clone();
        }
        if input.get("limit").is_some() {
            let value = read(input, "limit", "number", name)?;
            let n = value.as_f64().unwrap();
            ensure!(
                n >= 0. && n.fract() == 0.,
                "{name} requires limit to be a non-negative integer"
            );
            params["limit"] = value;
        }
    }
    Ok(Call {
        method,
        args: vec![params],
    })
}
fn read(input: &Value, key: &str, kind: &str, name: &str) -> Result<Value> {
    let v = &input[key];
    ensure!(
        match kind {
            "string" => v.as_str().is_some_and(|s| !s.is_empty()),
            "boolean" => v.is_boolean(),
            "number" => v.is_number(),
            _ => false,
        },
        "{name} requires {key}"
    );
    Ok(v.clone())
}
fn locator(v: &Value, name: &str) -> Result<Value> {
    ensure!(v.is_object(), "{name} requires locator");
    let kind = read(v, "kind", "string", name)?;
    if let Some(index) = v.get("index") {
        ensure!(
            index.as_f64().is_some_and(|n| n >= 0. && n.fract() == 0.),
            "{name} requires locator.index"
        );
    }
    let mut out = json!({"kind":kind});
    match kind.as_str().unwrap() {
        "css" => out["selector"] = read(v, "selector", "string", name)?,
        "testId" | "text" | "label" => out["value"] = read(v, "value", "string", name)?,
        "role" => {
            out["role"] = read(v, "role", "string", name)?;
            if v["name"].as_str().is_some_and(|s| !s.is_empty()) {
                out["name"] = v["name"].clone();
            }
        }
        "frame" => {
            ensure!(v["frame"].is_object(), "{name} requires locator.frame");
            ensure!(v["locator"].is_object(), "{name} requires locator.locator");
            out["frame"] = locator(&v["frame"], name)?;
            out["locator"] = locator(&v["locator"], name)?;
        }
        _ => bail!("{name} requires supported locator.kind"),
    };
    if matches!(kind.as_str(), Some("text" | "label" | "role")) && v["exact"].is_boolean() {
        out["exact"] = v["exact"].clone();
    }
    if let Some(index) = v.get("index") {
        out["index"] = index.clone();
    }
    Ok(out)
}
pub fn text_result(value: Value) -> Value {
    json!({"content":[{"type":"text","text":value.to_string()}]})
}
pub fn error_result(error: impl ToString) -> Value {
    json!({"isError":true,"content":[{"type":"text","text":error.to_string()}]})
}
pub fn output(call: &Call, value: Value) -> Value {
    let value = match call.method {
        "setVisibility" => json!({"visible":call.args[1]}),
        "setViewport" => json!({"viewport":call.args[1]}),
        "resetViewport" => json!({"reset":true}),
        "closeTab" => json!({"closed":true}),
        "click" | "cuaClick" | "domCuaClick" | "locatorClick" => json!({"clicked":true}),
        "type" => json!({"typed":true}),
        "press" | "locatorPress" => json!({"pressed":true}),
        "locatorFill" => json!({"filled":true}),
        "locatorSetChecked" => json!({"checked":true}),
        "locatorSelectOption" => json!({"selected":true}),
        "acceptDialog" => json!({"accepted":true}),
        "dismissDialog" => json!({"dismissed":true}),
        "clipboardWriteText" => json!({"written":true}),
        _ => value,
    };
    text_result(value)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_mcp_boundary() {
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../fixtures/browser-plugin-mcp-oracle.json"
        ))
        .unwrap();
        for (index, c) in cases.iter().enumerate() {
            let actual = match decode(c["name"].as_str().unwrap(), &c["args"]) {
                Ok(call) => {
                    let value = if call.method == "screenshot" {
                        json!({"mimeType":"image/png","base64":"AQID"})
                    } else {
                        json!({"method":call.method,"args":call.args})
                    };
                    output(&call, value)
                }
                Err(e) => error_result(e),
            };
            let mut expected = c["result"].clone();
            let mut actual = actual;
            for v in [&mut expected, &mut actual] {
                if v["isError"] != true {
                    let text = v["content"][0]["text"].as_str().unwrap();
                    v["content"][0]["text"] = serde_json::from_str(text).unwrap();
                }
            }
            assert_eq!(actual, expected, "case {index}: {}", c["name"]);
        }
    }
}
