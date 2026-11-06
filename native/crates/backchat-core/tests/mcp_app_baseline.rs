use anyhow::Result;
use backchat_core::{mcp_app_bridge as bridge, mcp_apps as apps};
use serde_json::{Value, json};
fn normalize(v: Value) -> Value {
    match v {
        Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                if f.fract() == 0. && f.abs() < (i64::MAX as f64) {
                    json!(f as i64)
                } else {
                    json!(f)
                }
            } else {
                Value::Number(n)
            }
        }
        Value::Array(a) => json!(a.into_iter().map(normalize).collect::<Vec<_>>()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, normalize(v))).collect()),
        v => v,
    }
}
#[test]
fn original_mcp_app_documents_discovery_display_and_pip_oracle() -> Result<()> {
    let f: Value = serde_json::from_str(include_str!("fixtures/mcp-app-oracle.json"))?;
    for (index, c) in f["fixtures"].as_array().unwrap().iter().enumerate() {
        let a = &c["args"];
        let strings = |v: &Value| {
            v.as_array()
                .unwrap()
                .iter()
                .map(|s| s.as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let rect = |v: &Value| serde_json::from_value::<bridge::PipRect>(v.clone()).unwrap();
        let actual = match c["method"].as_str().unwrap() {
            "find" => apps::find_tool(a[0].as_str(), a[1].as_array().unwrap(), a[2].as_str())
                .unwrap_or(Value::Null),
            "document" => json!(apps::document(
                a[0].as_str().unwrap(),
                (!a[1].is_null()).then_some(&a[1])
            )),
            "height" => json!(bridge::height(a[0].as_f64())),
            "frameHeight" => match a[0].as_str().unwrap() {
                "fullscreen" => json!("calc(100% - 36px)"),
                "pip" => json!("100%"),
                _ => json!(bridge::height(a[1].as_f64())),
            },
            "negotiate" => json!(bridge::negotiate(
                &strings(&a[0]),
                a[1].as_array().map(Vec::as_slice)
            )),
            "display" => json!(bridge::display(
                a[0].as_str().unwrap(),
                a[1].as_str().unwrap(),
                &strings(&a[2])
            )),
            "allow" => json!(bridge::allow(&a[0])),
            "arguments" => bridge::arguments(&a[0]),
            "result" => bridge::tool_result(Some(&a[0]), a[1] == true),
            "initial" => json!(bridge::initial(
                a[0]["width"].as_f64().unwrap(),
                a[0]["height"].as_f64().unwrap()
            )),
            "move" => json!(bridge::move_pip(
                rect(&a[0]),
                a[1].as_f64().unwrap(),
                a[2].as_f64().unwrap(),
                a[3]["width"].as_f64().unwrap(),
                a[3]["height"].as_f64().unwrap()
            )),
            "resize" => json!(bridge::resize_pip(
                rect(&a[0]),
                a[1].as_str().unwrap(),
                a[2].as_f64().unwrap(),
                a[3].as_f64().unwrap(),
                a[4]["width"].as_f64().unwrap(),
                a[4]["height"].as_f64().unwrap()
            )),
            _ => unreachable!(),
        };
        assert_eq!(
            normalize(actual),
            normalize(c["result"].clone()),
            "original case{index}: {} {a}",
            c["method"]
        );
    }
    Ok(())
}
#[test]
fn official_appbridge_handshake_notifications_modes_and_method_allowlist() -> Result<()> {
    let f: Value = serde_json::from_str(include_str!("fixtures/mcp-app-oracle.json"))?;
    let b = &f["bridge"];
    let mut host = bridge::Bridge::new(b["meta"].clone(), b["context"].clone(), b["tool"].clone());
    for (index, step) in b["steps"].as_array().unwrap().iter().enumerate() {
        let sent: Vec<_> = host
            .receive(&step["message"])
            .into_iter()
            .filter_map(|effect| {
                if let bridge::Effect::Send(v) = effect {
                    Some(v)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(json!(sent), step["result"], "official bridge step{index}");
    }
    Ok(())
}
#[test]
fn opaque_document_store_limits_and_host_resource_isolation() -> Result<()> {
    let documents = apps::Documents::default();
    let first = documents.register_app("<main>App</main>", None)?;
    assert!(
        documents
            .resolve(&first)
            .unwrap()
            .contains("Content-Security-Policy")
    );
    assert!(documents.resolve(&first.replace("view", "other")).is_none());
    assert!(documents.resolve(&format!("{first}/nested")).is_none());
    assert!(documents.register("x".repeat(4 * 1024 * 1024 + 1)).is_err());
    for _ in 0..128 {
        documents.register("x".into())?;
    }
    assert!(documents.resolve(&first).is_none());
    Ok(())
}
