use backchat_core::native_agents::*;
use serde_json::Value;
#[test]
fn original_native_agent_oracle() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/native-agent-oracle.json")).unwrap();
    let mut failures = vec![];
    for (i, c) in cases.iter().enumerate() {
        let args = &c["args"];
        let v = &args[0];
        let context = args.get(1).filter(|v| !v.is_null());
        let result = match c["method"].as_str().unwrap() {
            "detectNativeAgentRawEvent" | "detectCodexNativeAgentRawEvent" => {
                detect_native_agent_raw_event(v)
            }
            "detectNativeAgentToolEvent" => detect_native_agent_tool_event(v, context),
            "detectCodexNativeAgentToolEvent" => detect_codex_native_agent_tool_event(v, context),
            "detectClaudeCodeNativeAgentToolEvent" => {
                detect_claude_code_native_agent_tool_event(v, context)
            }
            "detectClaudeCodeNativeAgentTranscript" => {
                detect_claude_code_native_agent_transcript(v)
            }
            "decodeNativeAgentTranscript" => decode_native_agent_transcript(
                v,
                args[1].as_str().unwrap(),
                args[2].as_str().unwrap(),
            ),
            "dshNativeAgentUpdates" => dsh_native_agent_updates(v),
            "dshNativeAgentTranscript" => dsh_native_agent_transcript(v),
            m => panic!("{m}"),
        };
        let actual = serde_json::to_value(result).unwrap();
        if actual != c["expected"] {
            failures.push(format!(
                "case {i} {}: expected {} actual {}",
                c["method"], c["expected"], actual
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
