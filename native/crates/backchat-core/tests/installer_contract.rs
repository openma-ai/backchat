#![cfg(feature = "test-fixtures")]
use backchat_core::{
    agents::AgentInfo,
    installer::{AuthEvent, SetupService},
};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};
fn agent(mode: &str) -> AgentInfo {
    AgentInfo {
        id: "fixture".into(),
        label: "Fixture".into(),
        command: env!("CARGO_BIN_EXE_backchat-acp-fixture").into(),
        args: vec![],
        env: HashMap::from([("FIXTURE_AUTH".into(), mode.into())]),
        installed: true,
        enabled: true,
        featured: false,
        custom: true,
        icon: None,
        install_hint: None,
        homepage: None,
        registry_distribution: json!(null),
    }
}
#[test]
fn inspect_reports_auth_config_and_delayed_commands() {
    let dir = tempfile::tempdir().unwrap();
    let service = SetupService::new(dir.path().into());
    let ready = service.inspect(&agent("probe"), dir.path()).unwrap();
    assert_eq!(ready.status, "ready");
    assert_eq!(ready.auth["status"], "configured");
    assert_eq!(ready.config_options[0]["id"], "model");
    assert_eq!(ready.available_commands[0]["name"], "help");
    assert_eq!(ready.auth["supportsLogout"], true);
    let blocked = service.inspect(&agent("required"), dir.path()).unwrap();
    assert_eq!(blocked.status, "blocked-auth");
    assert_eq!(blocked.auth["status"], "needs-auth");
    assert_eq!(
        blocked.config_options[0]["id"], "model",
        "last confirmed configuration survives an auth-blocked probe"
    );
    assert!(
        service
            .logout(&agent("probe"), dir.path())
            .unwrap()
            .is_object()
    );
}
#[test]
fn terminal_auth_uses_advertised_arguments_without_rpc_authenticate() {
    let dir = tempfile::tempdir().unwrap();
    let service = SetupService::new(dir.path().into());
    let handle = service
        .authenticate(
            &agent("terminal"),
            dir.path(),
            Some("login"),
            BTreeMap::new(),
        )
        .unwrap();
    match handle.recv_timeout(Duration::from_secs(5)).unwrap() {
        AuthEvent::Terminal {
            request_id: None,
            launch,
        } => {
            assert_eq!(launch.command, env!("CARGO_BIN_EXE_backchat-acp-fixture"));
            assert_eq!(launch.args, ["login"]);
            assert_eq!(launch.env["AUTH_FIXTURE"], "yes");
            assert_eq!(launch.cwd, dir.path());
        }
        other => panic!("{other:?}"),
    }
}
#[test]
fn environment_auth_returns_only_explicit_advertised_values() {
    let dir = tempfile::tempdir().unwrap();
    let service = SetupService::new(dir.path().into());
    let inspection = service.inspect(&agent("env"), dir.path()).unwrap();
    assert_eq!(inspection.auth["status"], "needs-auth");
    let handle = service
        .authenticate(
            &agent("env"),
            dir.path(),
            Some("key"),
            BTreeMap::from([
                ("FIXTURE_API_KEY".into(), "test-value".into()),
                ("UNRELATED".into(), "ignore".into()),
            ]),
        )
        .unwrap();
    match handle.recv_timeout(Duration::from_secs(5)).unwrap() {
        AuthEvent::Environment { values } => assert_eq!(
            values,
            BTreeMap::from([("FIXTURE_API_KEY".into(), "test-value".into())])
        ),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        handle.recv_timeout(Duration::from_secs(5)).unwrap(),
        AuthEvent::Completed { .. }
    ));
}
#[test]
fn gateway_auth_and_legacy_terminal_callbacks_preserve_payloads() {
    let dir = tempfile::tempdir().unwrap();
    let service = SetupService::new(dir.path().into());
    let handle = service
        .authenticate(
            &agent("gateway"),
            dir.path(),
            Some("gateway"),
            BTreeMap::from([
                ("baseUrl".into(), "https://example.invalid/v1".into()),
                ("api-key".into(), "fixture-key".into()),
            ]),
        )
        .unwrap();
    match handle.recv_timeout(Duration::from_secs(5)).unwrap() {
        AuthEvent::Completed { result } => assert_eq!(
            result["_meta"]["gateway"]["headers"]["Authorization"],
            "Bearer fixture-key"
        ),
        other => panic!("{other:?}"),
    }
    let legacy = service
        .authenticate(&agent("legacy"), dir.path(), None, BTreeMap::new())
        .unwrap();
    match legacy.recv_timeout(Duration::from_secs(5)).unwrap() {
        AuthEvent::Terminal {
            request_id: Some(id),
            launch,
        } => {
            assert_eq!(launch.env["AUTH_TEST"], "yes");
            legacy
                .reply(id, Ok(json!({"terminalId":"visible-terminal"})))
                .unwrap();
        }
        other => panic!("{other:?}"),
    }
    match legacy.recv_timeout(Duration::from_secs(5)).unwrap() {
        AuthEvent::Completed { result } => assert_eq!(result["terminalId"], "visible-terminal"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn cached_setup_preserves_original_format_and_invalidates_changed_auth_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let service = SetupService::new(dir.path().into());
    let marker = dir.path().join("fail-probe");
    let mut entry = agent("probe");
    entry.env.insert(
        "FIXTURE_SETUP_EXIT".into(),
        marker.to_string_lossy().into_owned(),
    );
    let live = service.inspect(&entry, dir.path()).unwrap();
    assert_eq!(live.auth["status"], "configured");
    let cache: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("agent-probe-cache.json")).unwrap())
            .unwrap();
    assert_eq!(cache["version"], 1);
    assert_eq!(
        cache["agents"]["fixture"]["config_options"][0]["id"],
        "model"
    );
    assert_eq!(
        cache["agents"]["fixture"]["auth_inputs_key"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    std::fs::write(marker, "fail").unwrap();
    let retained = service.inspect(&entry, dir.path()).unwrap();
    assert_eq!(retained.status, "degraded");
    assert_eq!(retained.auth["status"], "configured");
    assert!(retained.error.is_some());
    assert_eq!(retained.config_options[0]["id"], "model");
    entry.env.insert("NEW_CREDENTIAL".into(), "changed".into());
    let changed = service.cached_inspection(&entry, dir.path()).unwrap();
    assert_eq!(changed.auth["status"], "unknown");
    assert_eq!(changed.config_options[0]["id"], "model");
}

#[test]
fn observed_live_logout_preserves_normalized_methods_and_config_without_probe() {
    let root = tempfile::tempdir().unwrap();
    let service = SetupService::new(root.path().into());
    let mut entry = agent("env");
    let capture = root.path().join("wire.jsonl");
    entry
        .env
        .insert("FIXTURE_CAPTURE".into(), capture.display().to_string());
    let initial = service.inspect(&entry, root.path()).unwrap();
    let before = std::fs::read(&capture).unwrap();
    service.observe_auth(&entry,root.path(),&serde_json::json!({"status":"needs-auth","message":"Logged out. Sign in again to continue.","supportsLogout":true})).unwrap();
    let after = service.cached_inspection(&entry, root.path()).unwrap();
    assert_eq!(after.status, "blocked-auth");
    assert_eq!(after.auth["methods"], initial.auth["methods"]);
    assert_eq!(after.config_options, initial.config_options);
    assert_eq!(std::fs::read(capture).unwrap(), before);
}
