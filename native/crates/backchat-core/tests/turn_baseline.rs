use backchat_core::turn::TurnProjector;
use serde_json::Value;
#[test]
fn matches_original_existing_turn_tests() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../../fixtures/turn-baseline.json")).unwrap();
    for (i, case) in cases.iter().enumerate() {
        let mut p = TurnProjector::new();
        for event in case["events"].as_array().unwrap() {
            p.apply(event["payload"].clone());
        }
        assert_eq!(
            p.snapshot(),
            case["expected"],
            "baseline {i}: {}",
            case["name"]
        );
    }
}
