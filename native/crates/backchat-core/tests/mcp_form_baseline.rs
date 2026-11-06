use anyhow::Result;
use backchat_core::mcp_form;
use serde_json::Value;
#[test]
fn original_form_initialization_and_save() -> Result<()> {
    let f: Value = serde_json::from_str(include_str!("fixtures/mcp-form-oracle.json"))?;
    for (index, c) in f["fixtures"].as_array().unwrap().iter().enumerate() {
        let result = if c["method"] == "initial" {
            mcp_form::initial(c.get("server").filter(|s| !s.is_null()))
        } else {
            mcp_form::build(
                &c["form"],
                c["server"]["id"].as_str(),
                f["suffix"].as_str().unwrap(),
            )
            .unwrap_or(Value::Null)
        };
        assert_eq!(result, c["result"], "case {index}");
    }
    Ok(())
}
