use backchat_core::protocol::*;
use serde_json::Value;
#[test]
fn all_native_decoders_match_original_common_0_11_1() {
    let rows: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/protocol-oracle.json")).unwrap();
    for row in &rows {
        let wire = &row["wire"];
        let context = &row["context"];
        let actual = match row["decoder"].as_str().unwrap() {
            "managed" => decode_managed_stream_event(wire, context),
            "managed_session" => decode_managed_session_event(wire, context),
            "openai_item" => decode_openai_agents_item(wire, context),
            "openai_turn" => decode_openai_agents_turn(wire, context),
            "openai_stream" => decode_openai_agents_stream_event(wire, context).map(Value::Array),
            "openai_pending" => decode_openai_agents_pending_actions(wire, context),
            "cursor" => decode_cursor_cloud_run_stream_event(wire, context).map(Value::Array),
            "create" => create_openma_event(wire),
            _ => unreachable!(),
        }
        .unwrap_or_else(|e| panic!("{}: {e:#}", row["name"]));
        assert_eq!(
            actual, row["expected"],
            "case {} input {}",
            row["name"], wire
        );
    }
    assert!(
        rows.len() > 150,
        "Every original discriminator and relevant boundary must be covered"
    );
}
