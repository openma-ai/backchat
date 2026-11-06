use serde_json::Value;
#[test]
fn original_cloud_and_direct_task_projections() {
    let rows: Value =
        serde_json::from_str(include_str!("../../../fixtures/openma-projection.json")).unwrap();
    for row in rows.as_array().unwrap() {
        let actual =
            backchat_core::openma_projection::project_openma_task(&row["snapshot"]).unwrap();
        assert_eq!(actual, row["expected"], "{}", row["name"]);
    }
}
