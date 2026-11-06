use backchat_core::background_process as p;
use serde_json::{Value, json};
#[test]
fn original_background_ui_status_oracle() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/background-process-oracle.json")).unwrap();
    for c in cases {
        let args = &c["args"];
        let actual = if c["kind"] == "status" {
            p::presentation(&args[0], args[1] == true)
        } else {
            p::after_exit(&args[0], &args[1])
        };
        assert_eq!(actual, c["expected"], "{c}")
    }
}
#[cfg(feature = "test-fixtures")]
#[test]
fn actual_acp_terminal_survives_turn_lists_snapshot_stops_and_releases() {
    use backchat_core::{
        acp::AgentCommand,
        runtime::{Command, Event, Runtime, StartSession},
    };
    use std::{
        collections::BTreeMap,
        time::{Duration, Instant},
    };
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new().unwrap();
    let local_id = format!("background-{}", uuid::Uuid::new_v4());
    runtime
        .send(Command::Start(StartSession {
            local_id: local_id.clone(),
            agent: AgentCommand {
                program: env!("CARGO_BIN_EXE_backchat-acp-fixture").into(),
                args: vec![],
                env: BTreeMap::new(),
            },
            cwd: root.path().into(),
            acp_session_id: None,
            mcp_servers: vec![],
        }))
        .unwrap();
    loop {
        if matches!(
            runtime.recv_timeout(Duration::from_secs(5)).unwrap(),
            Event::SessionReady { .. }
        ) {
            break;
        }
    }
    runtime
        .send(Command::Prompt {
            local_id: local_id.clone(),
            turn_id: "background".into(),
            prompt: vec![json!({"type":"text","text":"background-terminal"})],
        })
        .unwrap();
    loop {
        if matches!(
            runtime.recv_timeout(Duration::from_secs(5)).unwrap(),
            Event::TurnComplete { .. }
        ) {
            break;
        }
    }
    let processes = p::list(Some(&local_id));
    assert_eq!(processes.len(), 1);
    let process = &processes[0];
    assert_eq!(process["command"], "/bin/sh");
    assert_eq!(process["exited"], false);
    let id = process["terminalId"].as_str().unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !p::snapshot(id).unwrap()["output"]
        .as_str()
        .unwrap()
        .contains("世界")
    {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10))
    }
    p::kill(id);
    let deadline = Instant::now() + Duration::from_secs(5);
    let snapshot = loop {
        let v = p::snapshot(id).unwrap();
        if v["exited"] == true {
            break v;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10))
    };
    assert_eq!(snapshot["terminationReason"], "user_kill");
    assert_eq!(snapshot["signal"], "SIGTERM");
    assert_eq!(p::presentation(&snapshot, false)["status"], "cancelled");
    assert!(
        snapshot["output"]
            .as_str()
            .unwrap()
            .contains("Background process ready")
    );
    assert_eq!(p::list(Some(&local_id)).len(), 1);
    p::kill(id);
    runtime
        .send(Command::Close {
            local_id: local_id.clone(),
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while p::snapshot(id).is_some() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10))
    }
    assert!(p::list(Some(&local_id)).is_empty());
}
#[cfg(feature = "test-fixtures")]
#[test]
fn background_lifecycle_is_canonical_durable_and_replayable() {
    use backchat_core::{
        acp::AgentCommand,
        runtime::{Command, Event, Runtime, StartSession},
        storage::{SessionInput, SessionStore},
    };
    use std::{
        collections::BTreeMap,
        time::{Duration, Instant},
    };
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("config.toml"),
        "[browser]\nenabled = false\n",
    )
    .unwrap();
    let store = SessionStore::open(root.path().join("sessions.db")).unwrap();
    let local_id = format!("durable-process-{}", uuid::Uuid::new_v4());
    store
        .upsert_session(&SessionInput {
            id: local_id.clone(),
            agent_id: "fixture".into(),
            cwd: root.path().to_string_lossy().into(),
            ..Default::default()
        })
        .unwrap();
    let runtime = Runtime::shared(root.path()).unwrap();
    runtime
        .send(Command::Start(StartSession {
            local_id: local_id.clone(),
            agent: AgentCommand {
                program: env!("CARGO_BIN_EXE_backchat-acp-fixture").into(),
                args: vec![],
                env: BTreeMap::new(),
            },
            cwd: root.path().into(),
            acp_session_id: None,
            mcp_servers: vec![],
        }))
        .unwrap();
    loop {
        if matches!(
            runtime.recv_timeout(Duration::from_secs(5)).unwrap(),
            Event::SessionReady { .. }
        ) {
            break;
        }
    }
    runtime
        .send(Command::Prompt {
            local_id: local_id.clone(),
            turn_id: "background".into(),
            prompt: vec![json!({"type":"text","text":"background-terminal"})],
        })
        .unwrap();
    let mut canonical = vec![];
    loop {
        let e = runtime.recv_timeout(Duration::from_secs(5)).unwrap();
        if let Event::BackgroundProcess {
            canonical: Some(value),
            ..
        } = &e
        {
            canonical.push(value.clone())
        }
        if matches!(e, Event::TurnComplete { .. }) {
            break;
        }
    }
    let process = p::list(Some(&local_id)).remove(0);
    let id = process["terminalId"].as_str().unwrap();
    let view = p::view(id).unwrap();
    p::kill(id);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let e = runtime
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        if let Event::BackgroundProcess {
            canonical: Some(value),
            ..
        } = &e
        {
            canonical.push(value.clone());
        }
        if matches!(e, Event::TerminalExited { .. }) {
            break;
        }
    }
    let history = store.load_history(&local_id).unwrap();
    for value in &canonical {
        assert!(history.iter().any(|e| e.r#type == "openma_event"
            && serde_json::from_str::<Value>(&e.data).unwrap()["event_id"] == value["event_id"]));
    }
    assert!(canonical.len() >= 3);
    let phases = canonical
        .iter()
        .filter_map(|v| v.get("type").and_then(Value::as_str))
        .collect::<Vec<_>>();
    assert!(phases.contains(&"work_item.started"), "{canonical:?}");
    assert!(phases.contains(&"work_item.killed"), "{canonical:?}");
    runtime.send(Command::Close { local_id }).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while p::snapshot(id).is_some() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    let retained = view.snapshot();
    assert_eq!(retained["terminationReason"], "user_kill");
    assert_eq!(retained["exited"], true);
}
