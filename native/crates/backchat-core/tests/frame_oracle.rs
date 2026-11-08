use serde_json::Value;
#[test]
fn original_long_frame_filter_and_attribution_cases_match() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/frame-oracle.json")).unwrap();
    assert_eq!(cases.len(), 160);
    for (i, c) in cases.iter().enumerate() {
        assert_eq!(
            backchat_core::telemetry::frames::attributes(&c["entry"], c["route"].as_str())
                .unwrap_or(Value::Null),
            c["expected"],
            "original case {i}"
        );
    }
}
