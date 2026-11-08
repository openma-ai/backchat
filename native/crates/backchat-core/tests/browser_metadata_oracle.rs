use backchat_core::browser_metadata;
use serde_json::Value;
#[test]
fn original_browser_metadata_cases() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/browser-metadata-oracle.json")).unwrap();
    assert_eq!(cases.len(), 47);
    for (case_index, case) in cases.iter().enumerate() {
        if case["kind"] == "title" {
            assert_eq!(
                serde_json::to_value(browser_metadata::title(case["title"].as_str().unwrap()))
                    .unwrap(),
                case["expected"],
                "case {case_index}"
            );
        } else {
            let mut row = case["before"].clone();
            browser_metadata::update_history(
                &mut row,
                case["title"].as_str(),
                case["favicon"].as_str(),
            );
            assert_eq!(row, case["expected"], "case {case_index}");
        }
    }
}
