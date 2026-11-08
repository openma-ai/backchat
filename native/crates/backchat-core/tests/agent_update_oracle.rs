use backchat_core::agent_updates;
use serde_json::Value;
#[test]
fn original_managed_update_state() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/agent-update-oracle.json")).unwrap();
    let root =
        std::env::temp_dir().join(format!("backchat-update-oracle-{}", uuid::Uuid::new_v4()));
    for (i, c) in cases.iter().enumerate() {
        let actual = match c["kind"].as_str().unwrap() {
            "error" => {
                Value::String(agent_updates::error_kind(c["error"].as_str().unwrap()).into())
            }
            "version" => Value::Bool(agent_updates::strictly_newer(
                c["a"].as_str().unwrap(),
                c["b"].as_str().unwrap(),
            )),
            "package" => Value::String(agent_updates::npm_name(c["spec"].as_str().unwrap()).into()),
            "state" => {
                let root = root.join(i.to_string());
                for (path, contents) in c["files"].as_object().unwrap() {
                    let path = root.join(path);
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(
                        path,
                        contents
                            .as_str()
                            .unwrap()
                            .replace("$ROOT", root.to_str().unwrap()),
                    )
                    .unwrap();
                }
                serde_json::to_value(agent_updates::read(&root, &c["entry"])).unwrap()
            }
            _ => unreachable!(),
        };
        assert_eq!(actual, c["expected"], "case {i}: {c}");
    }
    let _ = std::fs::remove_dir_all(root);
}
