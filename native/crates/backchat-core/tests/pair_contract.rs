#![cfg(feature = "test-fixtures")]
use backchat_core::{
    acp::AgentCommand,
    pair::{PairManager, PairMember},
    runtime::{Command, Event, Runtime},
    storage::SessionStore,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};
fn member(id: &str) -> PairMember {
    PairMember {
        session_id: id.into(),
        agent_id: "fixture".into(),
        agent: AgentCommand {
            program: env!("CARGO_BIN_EXE_backchat-acp-fixture").into(),
            args: vec![],
            env: BTreeMap::new(),
        },
    }
}
fn until(rx: &Receiver<Value>, predicate: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let end = Instant::now() + Duration::from_secs(12);
    let mut events = vec![];
    loop {
        events.push(
            rx.recv_timeout(end.saturating_duration_since(Instant::now()))
                .expect("pair event before timeout"),
        );
        if predicate(&events) {
            return events;
        }
    }
}
fn wait_started(runtime: &Runtime, n: usize) {
    let end = Instant::now() + Duration::from_secs(8);
    let mut seen = std::collections::HashSet::new();
    while seen.len() < n {
        if let Event::TurnStarted { local_id, .. } = runtime
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            seen.insert(local_id);
        }
    }
}
#[test]
fn two_real_children_preserve_order_shared_turn_and_independent_managed_workspaces() {
    let d = tempfile::tempdir().unwrap();
    let rt = Runtime::shared(d.path()).unwrap();
    let manager = PairManager::new(d.path(), rt.sender()).unwrap();
    let rx = manager.subscribe();
    manager
        .start("pair", vec![member("second"), member("first")], None)
        .unwrap();
    let ready = until(&rx, |e| e.iter().any(|e| e["type"] == "pair.ready"));
    let ready = ready.iter().find(|e| e["type"] == "pair.ready").unwrap();
    assert_eq!(ready["members"][0]["session_id"], "second");
    assert_eq!(ready["members"][1]["session_id"], "first");
    assert!(d.path().join("sessions/first/.git").is_dir());
    assert_ne!(ready["members"][0]["cwd"], ready["members"][1]["cwd"]);
    assert!(ready["members"][0]["openma_event"].is_object());
    manager
        .start("pair", vec![member("not-spawned")], None)
        .unwrap();
    assert!(!manager.owns("not-spawned"));
    manager.prompt("pair", "shared-turn", "fork-point").unwrap();
    let events = until(&rx, |e| {
        e.iter().filter(|e| e["type"] == "pair.complete").count() == 2
    });
    for id in ["first", "second"] {
        assert!(events.iter().any(|e| e["type"] == "pair.event"
            && e["member_session_id"] == id
            && e["turn_id"] == "shared-turn"
            && e["event"]["content"]["text"] == "A completed answer."));
        assert!(events.iter().any(|e| e["type"] == "pair.complete"
            && e["member_session_id"] == id
            && e["openma_event"]["type"] == "turn.completed"));
    }
    let store = SessionStore::open(d.path().join("sessions.db")).unwrap();
    assert_eq!(store.list_pair_members("pair").unwrap().len(), 2);
    assert_eq!(
        store.get_pair_session("pair").unwrap().unwrap().title,
        "fork-point"
    );
    for id in ["first", "second"] {
        assert!(
            store
                .load_history(id)
                .unwrap()
                .iter()
                .any(|e| e.r#type == "user_prompt")
        );
    }
    manager.announce();
    let events = until(&rx, |e| e.iter().any(|e| e["type"] == "pair.ready"));
    assert_eq!(events.last().unwrap()["members"][0]["session_id"], "second");
    manager.dispose("pair").unwrap();
    until(&rx, |e| e.iter().any(|e| e["type"] == "pair.disposed"));
    assert!(!manager.owns("first"));
    rt.send(Command::Shutdown).unwrap();
}
#[test]
fn release_does_not_stop_member_and_cancel_targets_only_remaining_member() {
    let d = tempfile::tempdir().unwrap();
    let rt = Runtime::shared(d.path()).unwrap();
    let manager = PairManager::new(d.path(), rt.sender()).unwrap();
    let rx = manager.subscribe();
    manager
        .start(
            "pair",
            vec![member("a"), member("b")],
            Some(d.path().into()),
        )
        .unwrap();
    until(&rx, |e| e.iter().any(|e| e["type"] == "pair.ready"));
    manager.prompt("pair", "running", "stall").unwrap();
    wait_started(&rt, 2);
    manager.release_member("pair", "a").unwrap();
    let source: Value =
        serde_json::from_str(include_str!("fixtures/pair-release-oracle.json")).unwrap();
    let released = SessionStore::open(d.path().join("sessions.db"))
        .unwrap()
        .get_session("a")
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::json!({"agent_id":released.agent_id,"cwd":released.cwd,"pair_id":released.pair_id,"stillRouted":manager.owns("a")}),
        source
    );
    assert!(!manager.owns("a"));
    assert!(manager.owns("b"));
    manager.cancel("pair", "wrong-turn").unwrap();
    manager.cancel("pair", "running").unwrap();
    let events = until(&rx, |e| {
        e.iter()
            .any(|e| e["session_event"]["type"] == "session.cancelled")
    });
    assert!(events.iter().any(|e| e["type"] == "pair.session_event"
        && e["session_event"]["type"] == "session.cancelled"
        && e["member_session_id"] == "b"));
    assert!(
        !events
            .iter()
            .any(|e| e["type"] == "pair.complete" && e["member_session_id"] == "a")
    );
    rt.send(Command::Snapshot {
        local_id: "a".into(),
    })
    .unwrap();
    let end = Instant::now() + Duration::from_secs(8);
    loop {
        if let Event::SnapshotState {
            local_id,
            active_turn_id,
            ..
        } = rt
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            if local_id == "a" {
                assert_eq!(active_turn_id.as_deref(), Some("running"));
                break;
            }
        }
    }
    manager.release_member("pair", "b").unwrap();
    until(&rx, |e| e.iter().any(|e| e["type"] == "pair.disposed"));
    rt.send(Command::Shutdown).unwrap();
}
#[test]
fn one_spawn_failure_does_not_unwind_surviving_agent() {
    let d = tempfile::tempdir().unwrap();
    let rt = Runtime::shared(d.path()).unwrap();
    let manager = PairManager::new(d.path(), rt.sender()).unwrap();
    let rx = manager.subscribe();
    let mut bad = member("bad");
    bad.agent.program = "/no/such/backchat-test-executable".into();
    manager
        .start("pair", vec![bad, member("good")], Some(d.path().into()))
        .unwrap();
    until(&rx, |e| {
        e.iter()
            .any(|e| e["type"] == "pair.error" && e["member_session_id"] == "bad")
    });
    let end = Instant::now() + Duration::from_secs(8);
    loop {
        if matches!(rt.recv_timeout(end.saturating_duration_since(Instant::now())).unwrap(),Event::SessionReady{local_id,..}if local_id=="good")
        {
            break;
        }
    }
    manager.prompt("pair", "survivor", "fork-point").unwrap();
    let events = until(&rx, |e| {
        e.iter()
            .any(|e| e["type"] == "pair.complete" && e["member_session_id"] == "good")
    });
    assert!(!events.iter().any(|e| e["type"] == "pair.ready"));
    manager.dispose("pair").unwrap();
    until(&rx, |e| e.iter().any(|e| e["type"] == "pair.disposed"));
    rt.send(Command::Shutdown).unwrap();
}

#[test]
fn persisted_pair_hydration_resumes_original_provider_sessions_on_next_prompt() {
    let d = tempfile::tempdir().unwrap();
    let mut settings = backchat_core::settings::SettingsStore::open(d.path()).unwrap();
    settings.patch(serde_json::json!({"agents":[{"id":"fixture","command_override":env!("CARGO_BIN_EXE_backchat-acp-fixture"),"args_override":[],"enabled":true}]})).unwrap();
    let store = SessionStore::open(d.path().join("sessions.db")).unwrap();
    store
        .upsert_pair_session("saved", "Previous pair", &d.path().to_string_lossy())
        .unwrap();
    for id in ["a", "b"] {
        store
            .upsert_session(&backchat_core::storage::SessionInput {
                id: id.into(),
                agent_id: "fixture".into(),
                cwd: d.path().to_string_lossy().into(),
                acp_session_id: Some(format!("saved-{id}")),
                pair_id: Some("saved".into()),
                ..Default::default()
            })
            .unwrap();
    }
    let rt = Runtime::shared(d.path()).unwrap();
    let manager = PairManager::new(d.path(), rt.sender()).unwrap();
    let rx = manager.subscribe();
    assert!(manager.hydrate("saved").unwrap());
    manager.announce();
    assert!(rx.try_recv().is_err());
    manager.prompt("saved", "resumed", "fork-point").unwrap();
    let events = until(&rx, |e| {
        e.iter().filter(|e| e["type"] == "pair.complete").count() == 2
    });
    assert!(events.iter().any(|e| e["type"] == "pair.ready"));
    assert_eq!(
        store.get_pair_session("saved").unwrap().unwrap().title,
        "Previous pair"
    );
    manager.dispose("saved").unwrap();
    until(&rx, |e| e.iter().any(|e| e["type"] == "pair.disposed"));
    rt.send(Command::Shutdown).unwrap();
}
