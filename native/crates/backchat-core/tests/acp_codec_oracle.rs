use backchat_core::protocol::*;
use serde_json::Value;
#[test]
fn canonical_acp_codec_matches_pinned_original() {
    let rows: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/acp-codec-oracle.json")).unwrap();
    let mut failures = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let wire = &row["input"];
        let c = &row["context"];
        let result = match row["method"].as_str().unwrap() {
            "decodeAcpSessionUpdate" => decode_acp_session_update("s", wire, c),
            "decodeAcpSessionNotification" => decode_acp_session_notification(wire, c),
            "decodeAcpAgentRequest" => decode_acp_agent_request(wire, c),
            "decodeAcpAgentNotification" => decode_acp_agent_notification(wire, c),
            "decodeAcpAgentResponse" => decode_acp_agent_response(wire, c),
            "decodeAcpClientResponse" => decode_acp_client_response(wire, c),
            "encodeAcpInput" => encode_acp_input(wire, c),
            _ => unreachable!(),
        };
        match result {
            Ok(value) if value == row["expected"] && row.get("error").is_none() => {}
            Err(_) if row.get("error").is_some() => {}
            other => failures.push(format!(
                "Case {i}: {} {wire}\nexpected {}\ngot {other:?}",
                row["method"], row["expected"]
            )),
        }
    }
    assert!(
        failures.is_empty(),
        "{} / {} original ACP cases differ:\n{}",
        failures.len(),
        rows.len(),
        failures.into_iter().take(15).collect::<Vec<_>>().join("\n")
    );
}
