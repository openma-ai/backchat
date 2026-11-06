use backchat_core::native_provider_events::*;
use serde_json::{Value, json};
#[test]
fn original_provider_adapter_oracle() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/native-provider-oracle.json")).unwrap();
    let mut failures = Vec::new();
    for (i, c) in cases.iter().enumerate() {
        let provider = c["provider"].as_str().unwrap();
        let mut got = detect(provider, &c["raw"], None, c.get("context"));
        if let Some(t) = c.get("tool") {
            got.extend(tool_updates(
                provider,
                t,
                c.get("context"),
                c.get("logical"),
            ));
        }
        if json!(got) != c["expected"] {
            failures.push(format!(
                "{i} {provider}: expected {} actual {}",
                c["expected"],
                json!(got)
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
