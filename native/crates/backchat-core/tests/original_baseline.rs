use backchat_core::{interaction, projects, tool_outcome};
use serde_json::{Value, json};

#[test]
fn matches_original_typescript_oracle() {
    let fixtures: Vec<Value> =
        serde_json::from_str(include_str!("../../../fixtures/shared-baseline.json")).unwrap();
    assert!(fixtures.len() > 600);
    for (index, fixture) in fixtures.iter().enumerate() {
        let input = &fixture["input"];
        let actual = match fixture["module"].as_str().unwrap() {
            "interaction" => serde_json::to_value(interaction::decide(
                input["agentId"].as_str(),
                serde_json::from_value(input["intent"].clone()).unwrap(),
                serde_json::from_value(input["transport"].clone()).unwrap(),
            ))
            .unwrap(),
            "tool_outcome" => {
                json!({"outcome":tool_outcome::outcome(input),"text":tool_outcome::result_text(input)})
            }
            "projects" => {
                let folders: Vec<String> =
                    serde_json::from_value(input["source_folders"].clone()).unwrap();
                let (source_folders, primary_folder) =
                    projects::normalize_project_folders(&folders, input["primary_folder"].as_str());
                json!({"source_folders":source_folders,"primary_folder":primary_folder})
            }
            other => panic!("unknown fixture module {other}"),
        };
        assert_eq!(
            actual, fixture["expected"],
            "original baseline mismatch at {index}: {input}"
        );
    }
}
