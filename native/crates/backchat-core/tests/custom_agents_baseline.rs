use anyhow::Result;
use backchat_core::custom_agents as shared;
use serde_json::{Value, json};
#[test]
fn original_shared_custom_agent_mappings() -> Result<()> {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/custom-agents-oracle.json"))?;
    for (index, f) in fixture["fixtures"].as_array().unwrap().iter().enumerate() {
        let a = &f["args"];
        let result: Result<Value> = match f["method"].as_str().unwrap() {
            "validateCustomAcpAgent" => shared::validate(&a[0]),
            "normalizeCustomAcpAgent" => Ok(shared::normalize(&a[0]).unwrap_or(Value::Null)),
            "normalizeCustomAcpAgents" => Ok(json!(shared::normalize_many(&a[0]))),
            "customAcpAgentsFromSettingsJson" => Ok(json!(shared::from_settings(&a[0]))),
            "customAcpAgentFromConfigTomlRow" => {
                Ok(shared::from_config_row(&a[0]).unwrap_or(Value::Null))
            }
            "customAcpAgentsFromConfigToml" => Ok(json!(shared::from_config(&a[0]))),
            "configTomlRowFromCustomAcpAgent" => Ok(shared::to_config_row(&a[0])),
            _ => unreachable!(),
        };
        if let Some(error) = f.get("error") {
            assert_eq!(
                result.unwrap_err().to_string(),
                error.as_str().unwrap(),
                "{index}"
            );
        } else {
            assert_eq!(result?, f["result"], "{index} {}", f["method"]);
        }
    }
    Ok(())
}
#[test]
fn original_file_migration_idempotence_and_corrupt_file_preservation() -> Result<()> {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/custom-agents-oracle.json"))?;
    for (index, f) in fixture["files"].as_array().unwrap().iter().enumerate() {
        let dir = tempfile::tempdir()?;
        let input = &f["input"];
        let config = dir.path().join("config.toml");
        let legacy = dir.path().join("settings.json");
        if let Some(s) = input["config"].as_str() {
            std::fs::write(&config, s)?;
        }
        std::fs::write(
            &legacy,
            input["legacy"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| input["legacy"].to_string()),
        )?;
        let result: Result<Value> = match input["action"].as_str().unwrap() {
            "migrate" => shared::migrate_legacy(dir.path()).map(|v| json!(v)),
            "upsert" => shared::upsert(dir.path(), &input["agent"]).map(|v| json!(v)),
            "remove" => shared::remove(dir.path(), input["id"].as_str().unwrap()).map(|v| json!(v)),
            _ => unreachable!(),
        };
        if f["error"].is_string() {
            assert!(result.is_err(), "case {index}");
        } else {
            assert_eq!(result?, f["result"], "case{index}");
            assert_eq!(json!(shared::migrate_legacy(dir.path())?), f["second"]);
        }
        let raw = std::fs::read_to_string(&config).ok();
        let actual = raw
            .as_ref()
            .map(|s| {
                toml::from_str::<toml::Value>(s)
                    .map(|v| serde_json::to_value(v).unwrap())
                    .unwrap_or(json!("INVALID"))
            })
            .unwrap_or(Value::Null);
        assert_eq!(actual, f["config"], "config case{index}");
        if f["config"] == "INVALID" {
            assert_eq!(raw.as_deref(), input["config"].as_str());
            assert!(shared::read(dir.path()).is_err());
        } else {
            assert_eq!(
                json!(shared::read(dir.path())?),
                f["read"],
                "read case{index}"
            );
        }
        let saved = std::fs::read_to_string(&legacy)?;
        let expected = f["settings"].as_str().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&saved).ok(),
            serde_json::from_str::<Value>(expected).ok(),
            "legacy case{index}"
        );
        if f["error"].is_string() {
            assert_eq!(saved, input["legacy"].to_string());
        }
        if input["config"]
            .as_str()
            .is_some_and(|s| s.starts_with("# User"))
        {
            assert!(raw.unwrap().starts_with("# User header\n# Keep this\n\n"));
        }
    }
    Ok(())
}
#[test]
fn settings_load_runs_legacy_migration_before_config_normalization() -> Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("settings.json"),json!({"harnesses":[{"id":"legacy","command":"npx","args":["--yes","package@beta","--prefer-offline"],"enabled":false}],"keep":"other product"}).to_string())?;
    let settings = backchat_core::settings::SettingsStore::open(dir.path())?;
    assert_eq!(
        settings.snapshot()["agents"],
        json!([{"id":"legacy","enabled":false,"command_override":"npx","args_override":["package@beta"],"env":[]}])
    );
    let json: Value = serde_json::from_slice(&std::fs::read(dir.path().join("settings.json"))?)?;
    assert_eq!(json, json!({"keep":"other product"}));
    Ok(())
}
