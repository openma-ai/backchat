use anyhow::Result;
use backchat_core::{local_files, session_artifacts as a};
use serde_json::{Value, json};
#[test]
fn original_artifact_provenance_and_related_review_oracle() -> Result<()> {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/session-artifacts-oracle.json"))?;
    for c in cases {
        let args = &c["args"];
        let actual = match c["fn"].as_str().unwrap() {
            "content_sources" => json!(a::content_sources(&args[0])),
            "tool_sources" => json!(a::tool_sources(&args[0])),
            "output_files" => json!(a::output_files(&args[0])),
            "file_paths" => json!(a::file_paths(&args[0])),
            "deliverable" => json!(a::deliverable(args[0].as_str().unwrap())),
            "codex_citations" => a::codex_citations(args[0].as_str().unwrap()),
            "html_paths" => json!(a::html_paths(&args[0])),
            "services" => json!(a::services(&args[0])),
            "provider_tool" => a::provider_tool(args[0].as_str().unwrap(), &args[1]),
            "cursor_raw" => a::cursor_raw(&args[0]),
            "related_reviews" => json!(local_files::related_reviews(
                &args[0]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
            )),
            "dedupe" => json!(a::dedupe(
                args[0].as_array().unwrap(),
                args[1].as_array().unwrap(),
                args[2].as_u64().unwrap() as usize,
                args[3].as_bool().unwrap()
            )),
            f => panic!("unknown {f}"),
        };
        assert_eq!(actual, c["expected"], "{} {:?}", c["fn"], args);
    }
    Ok(())
}
