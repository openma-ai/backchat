#![cfg(feature = "test-fixtures")]
use backchat_core::{
    acp::{AgentCommand, ForkSupport, fork_support},
    runtime::{Command, Event, Runtime, StartSession},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

fn start(directory: &std::path::Path) -> Runtime {
    let runtime = Runtime::new().unwrap();
    let mut env = BTreeMap::new();
    env.insert(
        "FIXTURE_FILE".into(),
        directory.join("file.txt").to_string_lossy().into_owned(),
    );
    runtime
        .send(Command::Start(StartSession {
            local_id: "s".into(),
            agent: AgentCommand {
                program: env!("CARGO_BIN_EXE_backchat-acp-fixture").into(),
                args: vec![],
                env,
            },
            cwd: directory.to_path_buf(),
            acp_session_id: None,
            mcp_servers: vec![],
        }))
        .unwrap();
    until(&runtime, |e| matches!(e, Event::SessionReady { .. }));
    runtime
        .send(Command::SetPermissionPolicy {
            local_id: "s".into(),
            policy: backchat_core::runtime::PermissionPolicy::Ask,
        })
        .unwrap();
    runtime
}
fn until(runtime: &Runtime, predicate: impl Fn(&Event) -> bool) -> Vec<Event> {
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut events = vec![];
    loop {
        let event = runtime
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("runtime event before deadline");
        let done = predicate(&event);
        events.push(event);
        if done {
            return events;
        }
    }
}
fn prompt(runtime: &Runtime, id: &str, text: &str) {
    runtime
        .send(Command::Prompt {
            local_id: "s".into(),
            turn_id: id.into(),
            prompt: vec![json!({"type":"text","text":text})],
        })
        .unwrap();
}
fn completed(id: &str, event: &Event) -> bool {
    matches!(event,Event::TurnComplete{turn_id,..}if turn_id==id)
}
fn text(events: &[Event]) -> String {
    events
        .iter()
        .filter_map(|e| {
            if let Event::Update { params, .. } = e {
                params
                    .pointer("/update/content/text")
                    .and_then(Value::as_str)
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn response_boundary_and_queue_order_preserve_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let rt = start(dir.path());
    prompt(&rt, "one", "stall");
    let before = until(&rt, |e| matches!(e, Event::Update { .. }));
    assert!(
        !before
            .iter()
            .any(|e| matches!(e, Event::TurnComplete { .. }))
    );
    if let Event::Update {
        turn_id, params, ..
    } = before.last().unwrap()
    {
        assert_eq!(turn_id.as_deref(), Some("one"));
        assert_eq!(
            params["update"]["_meta"]["claudeCode"]["parentToolUseId"],
            "nested"
        );
    }
    prompt(&rt, "two", "second");
    until(
        &rt,
        |e| matches!(e,Event::PromptQueued{turn_id,..}if turn_id=="two"),
    );
    rt.send(Command::Cancel {
        local_id: "s".into(),
    })
    .unwrap();
    let events = until(&rt, |e| completed("two", e));
    let done = events.iter().position(|e| completed("one", e)).unwrap();
    let next = events
        .iter()
        .position(|e| matches!(e,Event::TurnStarted{turn_id,..}if turn_id=="two"))
        .unwrap();
    assert!(done < next);
    assert_eq!(text(&events), "second");
    assert!(
        matches!(&events[done],Event::TurnComplete{result,..}if result["stopReason"]=="cancelled")
    );
}

#[test]
fn pending_permissions_require_explicit_selection_and_cancel_is_answered() {
    let dir = tempfile::tempdir().unwrap();
    let rt = start(dir.path());
    prompt(&rt, "permission", "permission");
    let events = until(&rt, |e| matches!(e, Event::Request { .. }));
    assert!(events.iter().all(|e| !completed("permission", e)));
    rt.send(Command::Reply {
        local_id: "s".into(),
        request_id: json!("permission-1"),
        result: json!({"outcome":{"outcome":"selected","optionId":"not-offered"}}),
    })
    .unwrap();
    until(&rt, |e| matches!(e, Event::Error { .. }));
    rt.send(Command::Cancel {
        local_id: "s".into(),
    })
    .unwrap();
    let events = until(&rt, |e| completed("permission", e));
    assert!(
        events.iter().any(
            |e| matches!(e,Event::RequestResolved{request_id,..}if request_id=="permission-1")
        )
    );
    prompt(&rt, "allow", "permission");
    until(&rt, |e| matches!(e, Event::Request { .. }));
    rt.send(Command::Reply {
        local_id: "s".into(),
        request_id: json!("permission-1"),
        result: json!({"outcome":{"outcome":"selected","optionId":"allow"}}),
    })
    .unwrap();
    let events = until(&rt, |e| completed("allow", e));
    assert_eq!(text(&events), "permission accepted");
}

#[test]
fn filesystem_write_approval_read_slicing_and_terminal_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let rt = start(dir.path());
    prompt(&rt, "write", "write");
    until(
        &rt,
        |e| matches!(e,Event::Request{method,..}if method=="fs/write_text_file"),
    );
    assert!(!dir.path().join("file.txt").exists());
    rt.send(Command::Reply {
        local_id: "s".into(),
        request_id: json!("write-1"),
        result: json!({"approved":true}),
    })
    .unwrap();
    until(&rt, |e| completed("write", e));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
        "first\nsecond\nthird\n"
    );
    prompt(&rt, "read", "read");
    let events = until(&rt, |e| completed("read", e));
    assert_eq!(text(&events), "second");
    prompt(&rt, "terminal", "terminal");
    let events = until(&rt, |e| completed("terminal", e));
    let output: Value = serde_json::from_str(&text(&events)).unwrap();
    assert_eq!(output["truncated"], true);
    assert!(output["output"].as_str().unwrap().len() <= 9);
    assert_eq!(output["exitStatus"]["exitCode"], 0);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::TerminalExited { .. }))
    );
}

#[test]
fn config_and_rpc_errors_retain_typed_payload_and_exit_settles_turn() {
    let dir = tempfile::tempdir().unwrap();
    let rt = start(dir.path());
    rt.send(Command::SetConfig {
        local_id: "s".into(),
        config_id: "model".into(),
        value: json!("two"),
    })
    .unwrap();
    let events = until(
        &rt,
        |e| matches!(e,Event::Response{method,..}if method=="session/set_config_option"),
    );
    assert!(
        matches!(events.last(),Some(Event::Response{result,..})if result["configOptions"][0]["currentValue"]=="two")
    );
    prompt(&rt, "error", "error");
    let events = until(
        &rt,
        |e| matches!(e,Event::Error{turn_id:Some(id),..}if id=="error"),
    );
    assert!(
        matches!(events.last(),Some(Event::Error{error,..})if error["data"]["details"]=="retained")
    );
    prompt(&rt, "exit", "exit");
    let events = until(&rt, |e| matches!(e, Event::Exited { .. }));
    assert!(
        events
            .iter()
            .any(|e| matches!(e,Event::Error{turn_id:Some(id),..}if id=="exit"))
    );
    assert!(matches!(
        events.last(),
        Some(Event::Exited { code: Some(23), .. })
    ));
}

#[test]
fn authentication_does_not_replay_failed_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let rt = start(dir.path());
    prompt(&rt, "auth", "auth");
    until(
        &rt,
        |e| matches!(e,Event::Error{turn_id:Some(id),..}if id=="auth"),
    );
    rt.send(Command::Authenticate {
        local_id: "s".into(),
        method_id: "login".into(),
    })
    .unwrap();
    let events = until(&rt, |e| matches!(e, Event::SessionReady { .. }));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::TurnStarted { .. }))
    );
    prompt(&rt, "next", "after login");
    let events = until(&rt, |e| completed("next", e));
    assert_eq!(text(&events), "after login");
}

#[test]
fn fork_levels_are_capability_driven() {
    assert_eq!(fork_support(&json!({})), ForkSupport::None);
    assert_eq!(
        fork_support(&json!({"sessionCapabilities":{"fork":{}}})),
        ForkSupport::Session
    );
    assert_eq!(
        fork_support(
            &json!({"sessionCapabilities":{"fork":{}},"_meta":{"jetbrains":{"air":{"fork":{"version":1,"inclusive":true}}}}})
        ),
        ForkSupport::Message
    );
    let dir = tempfile::tempdir().unwrap();
    let rt = start(dir.path());
    rt.send(Command::Fork {
        local_id: "s".into(),
        cwd: dir.path().into(),
        message_id: None,
    })
    .unwrap();
    let events = until(
        &rt,
        |e| matches!(e,Event::Response{method,..}if method=="session/fork"),
    );
    assert!(
        matches!(events.last(),Some(Event::Response{result,..})if result["sessionId"]=="forked-session")
    );
}

#[test]
fn negotiated_steering_injects_without_opening_another_prompt_and_fallback_waits_for_permission() {
    let dir = tempfile::tempdir().unwrap();
    let rt = start(dir.path());
    prompt(&rt, "original", "permission");
    until(&rt, |e| matches!(e, Event::Request { .. }));
    rt.send(Command::Steer {
        local_id: "s".into(),
        turn_id: "steer".into(),
        prompt: vec![json!({"type":"text","text":"injected text"})],
    })
    .unwrap();
    let events = until(&rt, |e| matches!(e, Event::Update { .. }));
    assert!(
        events
            .iter()
            .any(|e| matches!(e,Event::Steering{outcome,..}if outcome=="injected"))
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e,Event::TurnStarted{turn_id,..}if turn_id=="steer"))
    );
    assert!(matches!(events.last(),Some(Event::Update{turn_id:Some(id),..})if id=="original"));
    rt.send(Command::Steer {
        local_id: "s".into(),
        turn_id: "fallback".into(),
        prompt: vec![json!({"type":"text","text":"fallback"})],
    })
    .unwrap();
    let events = until(
        &rt,
        |e| matches!(e,Event::PromptQueued{turn_id,..}if turn_id=="fallback"),
    );
    assert!(!events.iter().any(|e| matches!(
        e,
        Event::RequestResolved { .. } | Event::TurnComplete { .. }
    )));
    rt.send(Command::Reply {
        local_id: "s".into(),
        request_id: json!("permission-1"),
        result: json!({"outcome":{"outcome":"selected","optionId":"allow"}}),
    })
    .unwrap();
    let events = until(&rt, |e| completed("fallback", e));
    assert!(
        events
            .iter()
            .position(|e| completed("original", e))
            .unwrap()
            < events
                .iter()
                .position(|e| matches!(e,Event::TurnStarted{turn_id,..}if turn_id=="fallback"))
                .unwrap()
    );
}

#[test]
fn extension_started_turn_ignores_stale_idle_and_owns_its_output() {
    let dir = tempfile::tempdir().unwrap();
    let rt = start(dir.path());
    prompt(&rt, "original", "stall");
    until(&rt, |e| matches!(e, Event::Update { .. }));
    rt.send(Command::Steer {
        local_id: "s".into(),
        turn_id: "external".into(),
        prompt: vec![json!({"type":"text","text":"external"})],
    })
    .unwrap();
    let events = until(&rt, |e| completed("external", e));
    assert_eq!(text(&events), "external output");
    assert!(events.iter().any(|e|matches!(e,Event::Update{turn_id:Some(id),params,..}if id=="external"&&params["update"]["content"]["text"]=="external output")));
}

#[test]
fn fork_fingerprint_matches_common_and_explicit_invalid_capability_wins() {
    use backchat_core::acp::{ForkPoint, fork_request_meta, initialized_fork_support};
    let point = ForkPoint {
        message_id: "id".into(),
        message_text: "hello".into(),
        message_occurrence: 2,
    };
    assert_eq!(
        fork_request_meta(&point)["jetbrains"]["air"]["fork"]["messageFingerprint"],
        "sha256:2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );
    let initialized = json!({"agentInfo":{"name":"codex-acp","version":"1.10.0"},"agentCapabilities":{"sessionCapabilities":{"fork":{}}}});
    assert_eq!(initialized_fork_support(&initialized), ForkSupport::Message);
    let mut invalid = initialized.clone();
    invalid["agentCapabilities"]["_meta"] =
        json!({"jetbrains":{"air":{"fork":{"version":2,"inclusive":true}}}});
    assert_eq!(initialized_fork_support(&invalid), ForkSupport::Session);
}

#[test]
#[ignore = "requires BACKCHAT_ORIGINAL_SOURCE pointing to the installed original fixture"]
fn original_backchat_fixture_end_to_end() {
    let source = std::path::PathBuf::from(
        std::env::var("BACKCHAT_ORIGINAL_SOURCE").expect("original source directory"),
    );
    let dir = tempfile::tempdir().unwrap();
    let rt = Runtime::new().unwrap();
    let mut env = BTreeMap::new();
    env.insert("BACKCHAT_FAKE_FORK".into(), "message".into());
    env.insert("BACKCHAT_FAKE_SHORT_REPLY".into(), "1".into());
    rt.send(Command::Start(StartSession {
        local_id: "s".into(),
        agent: AgentCommand {
            program: "node".into(),
            args: vec![
                source
                    .join("e2e/fixtures/fake-acp-agent.mjs")
                    .to_string_lossy()
                    .into_owned(),
            ],
            env,
        },
        cwd: dir.path().into(),
        acp_session_id: None,
        mcp_servers: vec![],
    }))
    .unwrap();
    until(&rt, |e| matches!(e, Event::SessionReady { .. }));
    prompt(&rt, "write", "approve-workspace-artifact-e2e");
    let events = until(&rt, |e| matches!(e, Event::Request { .. }));
    let request_id = events
        .iter()
        .find_map(|e| {
            if let Event::Request { request_id, .. } = e {
                Some(request_id.clone())
            } else {
                None
            }
        })
        .unwrap();
    assert!(!dir.path().join("approved-output.txt").exists());
    rt.send(Command::Reply {
        local_id: "s".into(),
        request_id,
        result: json!({"outcome":{"outcome":"selected","optionId":"write:once"}}),
    })
    .unwrap();
    until(&rt, |e| completed("write", e));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("approved-output.txt")).unwrap(),
        "Approved in the linked project"
    );
    prompt(&rt, "stalled", "stall-until-cancelled-e2e");
    until(
        &rt,
        |e| matches!(e,Event::TurnStarted{turn_id,..}if turn_id=="stalled"),
    );
    prompt(&rt, "after", "native adapter parity");
    until(&rt, |e| matches!(e, Event::PromptQueued { .. }));
    rt.send(Command::Cancel {
        local_id: "s".into(),
    })
    .unwrap();
    let events = until(&rt, |e| completed("after", e));
    assert!(text(&events).contains("native adapter parity"));
}

#[test]
fn late_tool_updates_keep_original_turn_and_snapshot_keeps_confirmed_config() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = start(dir.path());
    prompt(&runtime, "old", "tool-owner-start");
    until(&runtime, |e| completed("old", e));
    prompt(&runtime, "new", "tool-owner-late");
    let events = until(&runtime, |e| completed("new", e));
    let tool = events
        .iter()
        .find(
            |e| matches!(e,Event::Update{params,..}if params["update"]["toolCallId"]=="late-tool"),
        )
        .unwrap();
    assert!(matches!(tool,Event::Update{turn_id:Some(id),..}if id=="old"));
    let message=events.iter().find(|e|matches!(e,Event::Update{params,..}if params["update"]["content"]["text"]=="current-turn")).unwrap();
    assert!(matches!(message,Event::Update{turn_id:Some(id),..}if id=="new"));
    runtime
        .send(Command::SetConfig {
            local_id: "s".into(),
            config_id: "model".into(),
            value: json!("two"),
        })
        .unwrap();
    until(
        &runtime,
        |e| matches!(e,Event::Response{method,..}if method=="session/set_config_option"),
    );
    runtime
        .send(Command::Snapshot {
            local_id: "s".into(),
        })
        .unwrap();
    let events = until(&runtime, |e| matches!(e, Event::SessionReady { .. }));
    let ready = events.last().unwrap();
    assert!(
        matches!(ready,Event::SessionReady{response,..}if response["configOptions"][0]["currentValue"]=="two")
    );
}

#[test]
fn shared_windows_observe_one_actor_and_persist_identical_chunks_once() {
    use backchat_core::storage::{SessionInput, SessionStore};
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::open(dir.path().join("sessions.db")).unwrap();
    store
        .upsert_session(&SessionInput {
            id: "shared".into(),
            agent_id: "fixture".into(),
            cwd: dir.path().to_string_lossy().into_owned(),
            ..Default::default()
        })
        .unwrap();
    let first = Runtime::shared(dir.path()).unwrap();
    let second = Runtime::shared(dir.path()).unwrap();
    first
        .send(Command::Start(StartSession {
            local_id: "shared".into(),
            agent: AgentCommand {
                program: env!("CARGO_BIN_EXE_backchat-acp-fixture").into(),
                args: vec![],
                env: BTreeMap::new(),
            },
            cwd: dir.path().into(),
            acp_session_id: None,
            mcp_servers: vec![],
        }))
        .unwrap();
    until(&first, |e| matches!(e, Event::SessionReady { .. }));
    until(&second, |e| matches!(e, Event::SessionReady { .. }));
    first
        .send(Command::Prompt {
            local_id: "shared".into(),
            turn_id: "same-one".into(),
            prompt: vec![json!({"type":"text","text":"repeated content"})],
        })
        .unwrap();
    until(&first, |e| completed("same-one", e));
    until(&second, |e| completed("same-one", e));
    first
        .send(Command::Prompt {
            local_id: "shared".into(),
            turn_id: "same-two".into(),
            prompt: vec![json!({"type":"text","text":"repeated content"})],
        })
        .unwrap();
    until(&first, |e| completed("same-two", e));
    until(&second, |e| completed("same-two", e));
    let history = store.load_history("shared").unwrap();
    assert_eq!(
        history
            .iter()
            .filter(|e| e.r#type == "agent_message_chunk")
            .count(),
        2,
        "broadcast views must not duplicate legitimate identical output"
    );
    first
        .send(Command::Prompt {
            local_id: "shared".into(),
            turn_id: "live".into(),
            prompt: vec![json!({"type":"text","text":"stall"})],
        })
        .unwrap();
    until(&first, |e| matches!(e, Event::Update { .. }));
    drop(first);
    let reopened = Runtime::shared(dir.path()).unwrap();
    reopened
        .send(Command::Snapshot {
            local_id: "shared".into(),
        })
        .unwrap();
    let events = until(&reopened, |e| matches!(e, Event::SnapshotState { .. }));
    assert!(
        matches!(events.last().unwrap(),Event::SnapshotState{active_turn_id:Some(id),active_prompt:Some(prompt),..}if id=="live"&&prompt[0]["text"]=="stall")
    );
    reopened
        .send(Command::Cancel {
            local_id: "shared".into(),
        })
        .unwrap();
    until(&reopened, |e| completed("live", e));
    reopened.send(Command::Shutdown).unwrap();
}
