use serde_json::Value;
#[test]
fn original_fork_point_oracle() {
    let rows: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/fork-point-oracle.json")).unwrap();
    for (i, row) in rows.iter().enumerate() {
        let actual = serde_json::to_value(backchat_core::side_sessions::fork_points(
            row["input"].as_array().unwrap(),
        ))
        .unwrap();
        assert_eq!(actual, row["expected"], "case {i}");
    }
}
